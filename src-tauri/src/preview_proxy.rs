//! Preview proxies: the decoded, enhanced and still unedited photograph at
//! about screen size, kept in the session's `.cache/previews/` (Capture
//! One's preview files, Lightroom's smart previews), for photographs outside
//! sessions in the app's cache folder. Develop renders from a proxy at once
//! while the RAW decodes in the background; exports, 100% zoom and every
//! full-resolution step keep using the full decode.
//!
//! Two kinds: the Standard proxy (about screen size, made whenever a
//! photograph is opened or its previews are built) and the 1:1 proxy (the
//! whole decode, built only on request). Both are unedited linear data, so an
//! edit never makes them stale: the recipe is rendered over them. When the
//! RAW cannot be read (offline: missing, or a cloud file not downloaded) the
//! photograph opens on them: on the 1:1 proxy at full resolution, else on the
//! Standard one.
//!
//! Each kind holds the decode variant it was last made for, usually the
//! master recipe's. When it is made again for another variant (a
//! decode-variant bump, a new edit) while a saved recipe, the master's or a
//! virtual copy's, still asks for the old one, the old file is kept beside
//! it under that variant's name (`kept_path_for_tag`), so that recipe still
//! opens offline; it goes once no saved recipe asks for it, and cache limits,
//! expiry and clearing count it like the others. Online nothing changes: a
//! recipe of another variant than the master's decodes the RAW.
//!
//! File: `RTPX`, format version (u32 LE), JSON header length (u32 LE), JSON
//! header, then the image in bands of rows: per band its row count and
//! compressed length (u32 LE) and the band's bytes, in the header's
//! `encoding`:
//!
//! - `jxl` with a `transfer` (format 3): lossy JPEG XL of the linear float
//!   pixels after a shadow-weighted transfer that decoding inverts
//!   (rawtonic_engine::proxy_codec), so edits that lift the shadows keep
//!   their grain.
//! - `jxl` without a transfer (format 2): the same of the linear values.
//! - `f16` (format 1): RGB half floats, per channel the difference to the
//!   left neighbour (wrapping u16) as a low-byte plane followed by a
//!   high-byte plane, deflated.
//!
//! Format 1 and 2 files are still read (offline photographs open on them);
//! they are replaced by format 3 ones the next time the photograph is
//! decoded or its previews are built.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::read::DeflateDecoder;
use half::f16;
use image::{DynamicImage, GenericImageView, Rgb32FImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app_settings::AppSettings;
use crate::image_loader::{
    BlackLevels, DeadTest, DecodeMeasures, DecodeVariant, HighlightRebuild, WarpPlanes,
};
use rawtonic_engine::proxy_codec::{self, Transfer};
use rawtonic_engine::source_facts::{self, SourceFacts};
use rawtonic_engine::source_frame;
use std::collections::HashMap;

const MAGIC: &[u8; 4] = b"RTPX";
const FORMAT_VERSION: u32 = 3;
/// Format versions still read (1: half floats only; 2: linear JPEG XL).
const READ_VERSIONS: [u32; 3] = [1, 2, 3];
/// Raise when decoding or enhancement changes what a decode produces, so old
/// proxies (and the thumbnails developed from them) are re-made.
/// 2: clipped sensor channels rebuilt before demosaicing (2026-10-04).
/// 3: own Bayer/X-Trans demosaicing, colour-pattern fixes (2026-10-05).
/// 4: clipped colours hidden by stray samples are rebuilt (2026-10-05).
/// 5: Panasonic/Olympus aspect-ratio crop at decode (2026-10-05).
/// 6: white/black levels and as-shot white balance fixed in rawler for
///    Sony, Samsung, Canon CRW/12-bit CR2, Kodak, Panasonic (2026-10-05).
/// 7: DNG camera calibration, analog balance and forward matrices (2026-10-05).
/// 8: DNG SDK white adaptation for warm and cool light (2026-10-06).
/// 9: as-shot white balance Camera Raw ignores (Nikon D1, PowerShot CRW,
///    matrix fallback white) (2026-10-06).
/// 10: Hasselblad H4D signed 3FR/FFF samples and file colour matrix (2026-10-06).
/// 11: Canon sRAW/mRAW levels and balance record (2026-10-06).
/// 12: Samsung GX20 DNGs with Adobe's matrices (2026-10-06).
/// 13: EOS 300D ISO 100 linearization (2026-10-06).
/// 14: Olympus E-10 levels and CFA, Phase One P20+ CFA (2026-10-06).
/// 15: white balance with the smallest multiplier at 1 (2026-10-06).
/// 16: X-Trans fine-grain smoothing after demosaicing (2026-10-06).
/// 17: grey-world white balance for the EOS D30 (2026-10-06).
/// 18: as-shot white balance for Mamiya ZD, Kodak DCS Pro 14N/14nx/SLR/c,
///     PowerShot G9 (2026-10-06).
/// 19: COOLPIX A1000/B700 built-in distortion (2026-10-06).
/// 20: Fujifilm stored corrections skipped where Camera Raw ignores them (2026-10-06).
/// 21: Pixel DNGs with Adobe's matrices; gain table maps beyond ProRAW (2026-10-06).
/// 22: gain table maps after BaselineExposure, DefaultBlackRender, unconverged
///     white search, embedded curves for cameras without Adobe profile (2026-10-06).
/// 23: four-colour sensors balanced with the largest multiplier at 1 (2026-10-06).
/// 24: FinePix F700/S2Pro/S5000/S7000 white balance like Adobe (2026-10-06).
/// 25: Epson R-D1 and Olympus SP350/SP500UZ/SP510UZ/SP550UZ white balance like Adobe (2026-10-06).
/// 26: Samsung GX-1L, Hasselblad Lunar/CF132/CFV-50c 3FR/CFV 100C, Phase One P40+ (2026-10-06).
/// 27: Nikon small NEF levels (2026-10-06).
/// 28: malformed DNG BaselineExposure ignored (2026-10-06).
/// 29: Panasonic superzoom distortion data no longer dropped (2026-10-06).
/// 30: lensfun default for five PowerShot compacts (2026-10-06).
/// 31: colour matrices normalised before blending (2026-10-06).
/// 32: Phase One IQ150/IQ3 100MP/Trichromatic and Credo 50 colour matrices (2026-10-06).
/// 33: Adobe matrices for eight more cameras (2026-10-06).
/// 34: DNG black level from masked areas (2026-10-06).
/// 35: Sigma lenses on Canon EOS R bodies match their lensfun profiles (2026-10-06).
/// 36: DNG vignette opcodes from OpcodeList2; no second 300D linearization for DNGs (2026-10-06).
/// 37: lensfun default for DNGs of Canon EOS R bodies (2026-10-06).
/// 38: Sony vignetting for Adobe DNG Converter files of Sony bodies (2026-10-06).
/// 39: vignetting from the lens profile embedded in Adobe DNG conversions (2026-10-06).
/// 40: distortion and framing from that profile; DNG DefaultUserCrop (2026-10-06).
/// 41: Sony aspect-ratio crops; Sony DNG distortion (2026-10-07).
/// 42: X-Trans demosaic without tile seams (2026-10-07).
/// 43: Adobe lens profiles (reverted).
/// 44: back to the camera's data and lensfun (2026-10-07).
/// 45: noise reduction against Capture One (Wiener bands, NR-aware
/// sharpening, colour on the denoised luminance) (2026-10-07).
/// 46: PowerShot Pro1 stored white balance (2026-10-07).
/// 47: saturation/lightness-dependent look residual (2026-10-07).
/// 48: per-make look tables (2026-10-07).
/// 49: X-Trans demosaic with one refinement pass (2026-10-07).
/// 50: DJI drone DNGs on the regular DNG path (2026-10-07).
/// 51: Camera Raw phone defaults (Whites/Blacks/Clarity) for phone DNGs (2026-10-07).
/// 52: Galaxy Expert RAW without the black ramp (2026-10-07).
/// 53: Canon CR3 lens data from CTMD record 14 (R5 Mark II, R6 Mark III) (2026-10-07).
/// 54: lensfun profiles at their converted distortion strength (2026-10-07).
/// 55: Sony ARW 6 compressed decoding (2026-10-07).
/// 56: X-Trans demosaic on the GPU (2026-10-07).
/// 57: Rawtonic's own tone curve and colour rendition; own curve choices (2026-10-11).
/// 58: highlight reconstruction without pink or green casts: two clipped
/// colours solved from the recorded one, fully clipped areas neutral at the
/// brightness around them (2026-10-16).
/// 59: Panasonic RW2 (v4) samples where a split block wraps, as LibRaw reads
/// them (2026-10-28).
/// 60: Phase One flat field on the red and blue pixels (H 25, P20+, P25,
/// P25+, P30, P45, P45+), lossless JPEG of DNGs before 1.1, Canon sRAW/mRAW
/// white by ISO (2026-11-19).
/// 61: Canon CR3 white at Adobe's per-body white (R5, R5 II, R6, R7, R8, R10,
/// R50, R50 V, 1D X III) and ColorData version 48 white offsets (2026-11-19).
/// 62: dithered linearization and curve lookups clamp instead of wrapping at
/// the table ends (JPEG-to-DNG and ProRAW highlights, small NEF) (2026-11-20).
/// 63: Hasselblad H4D-50 samples above 32767 read as highlights, not as
/// wrapped negatives (no speckle beside clipped skies) (2026-11-29).
/// 64: Leaf MOS orientation from the Leaf metadata (backs turned a quarter
/// developed on their side) (2026-11-29).
/// 65: unpacked Samsung SRW samples above the sensor's depth saturate
/// instead of keeping their low bits (WB2000 flag bits) (2026-11-29).
/// 66: a colour whose response bends over just below the white level, and
/// falls behind the other colours there, counts as clipped from the bend
/// (WB2000 magenta sun) (2026-11-29).
/// 67: Sony YCbCr raws (M and S raw sizes) are camera RGB under their as-shot
/// multipliers instead of balanced RGB under unity (2026-12-11).
/// 68: RAF decode uses fixed black levels for 22 Fujifilm models (2026-12-12).
pub const ENGINE_VERSION: u32 = 68;
/// What a reduced copy (a Standard proxy, a thumbnail's source) keeps of the
/// photograph's colours. 1: colours beyond sRGB (the working space's negative
/// channels) survive the reduction, as the export develops them (2026-11-21;
/// before, every reduction clamped them at 0 and the display differed).
/// Proxies without it (made before) are renewed while the RAW is available and
/// read as they are while it is not; the marker is no part of the key.
pub const DISPLAY_COPY: u32 = 1;
/// Rows per band of half floats (format 1; written by tests only).
#[cfg(test)]
const F16_ROWS_PER_BAND: u32 = 64;
/// Rows per band of JPEG XL (bands encode and decode in parallel; larger
/// ones keep the per-band overhead small).
const JXL_ROWS_PER_BAND: u32 = 256;
/// Long-edge sizes a proxy is made at: the smallest that covers the viewer's
/// fit preview, so resizing the window does not invalidate them.
pub const PROXY_SIZES: [u32; 4] = [2048, 2560, 3072, 3840];

/// Standard (about screen size) or 1:1 (the whole decode).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ProxyKind {
    Standard,
    Full,
}

/// What a proxy was made from; any difference makes it stale.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProxyKey {
    pub file_size: u64,
    pub modified_ns: u128,
    /// Decoder settings that change the decoded pixels.
    pub decoder: String,
    pub engine: u32,
}

/// How the bands of a proxy file are stored.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
enum Encoding {
    /// Lossless half floats (format 1 has nothing else).
    #[default]
    F16,
    /// Lossy JPEG XL of the linear pixels after the header's `transfer`
    /// (proxy_codec).
    Jxl,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
struct Header {
    key: ProxyKey,
    full_width: u32,
    full_height: u32,
    width: u32,
    height: u32,
    rows_per_band: u32,
    /// Hash of the source's first and last bytes (`content_sample`): a copy
    /// of the photograph with another modification time (`cp` without `-p`,
    /// some sync tools) keeps its proxies. Absent in older proxies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sample: Option<String>,
    /// Absent in format 1 (half floats).
    #[serde(default)]
    encoding: Encoding,
    /// The photograph: its path inside the session, or its absolute path
    /// outside sessions (`source_label`). Absent in format 1. The size
    /// limit for Standard previews keeps those of offline photographs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    /// What JPEG XL bands encode (absent in format 2: the linear values).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transfer: Option<Transfer>,
    /// What the rendering reads from the RAW besides its pixels (base look,
    /// colour, lens defaults...), so that the photograph renders offline as
    /// online (rawtonic_engine::source_facts). Absent before 2026-10-10:
    /// such previews render offline without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    facts: Option<SourceFacts>,
    /// The RAW's EXIF as the editor shows it (capture details offline).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exif: Option<HashMap<String, String>>,
    /// `DISPLAY_COPY` when written; absent before 2026-11-21.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_copy: Option<u32>,
    /// The decode variants (`variant_tag`) whose previews of this kind are
    /// kept beside this one for saved recipes that ask for them
    /// (`keep_superseded`). Absent before 2026-11-24 and when none are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    kept: Vec<String>,
}

impl Header {
    /// Whether this file is a reduced copy made before reductions kept colours
    /// beyond sRGB. A copy of the whole decode was never reduced.
    fn display_copy_is_stale(&self) -> bool {
        self.display_copy != Some(DISPLAY_COPY)
            && (self.width < self.full_width || self.height < self.full_height)
    }

    /// Whether this file is in the current encoding. Others are still read,
    /// and replaced whenever the RAW is decoded.
    fn is_current_encoding(&self) -> bool {
        self.encoding == Encoding::Jxl
            && self.transfer == Some(proxy_codec::TRANSFER)
            && self
                .facts
                .as_ref()
                .is_some_and(|facts| facts.version == source_facts::VERSION)
    }
}

/// A proxy read from disk: the reduced image and the size of the full decode.
pub struct Proxy {
    pub image: DynamicImage,
    pub full_width: u32,
    pub full_height: u32,
    /// What it was made from (its header's key).
    pub key: ProxyKey,
    /// The measures of the decode it was made from (its facts).
    pub measures: Option<DecodeMeasures>,
    /// Reduced before reductions kept colours beyond sRGB (`DISPLAY_COPY`).
    pub clamped: bool,
}

/// The measures a proxy's facts keep of the decode it was made from.
fn measures_of(facts: Option<&SourceFacts>) -> Option<DecodeMeasures> {
    facts.map(|facts| DecodeMeasures {
        noise_level: facts.noise_level,
        block_noise_level: facts.block_noise_level,
        image_key: facts.measured_image_key(),
        airlight: facts.airlight,
        image_spread: facts.image_spread,
    })
}

/// The library (session or catalog) folder holding `path`, if any
/// (`LibraryLayout::holding`).
pub fn session_root(path: &Path) -> Option<PathBuf> {
    rawtonic_catalog::layout::LibraryLayout::holding(path)
        .map(rawtonic_catalog::layout::LibraryLayout::into_directory)
}

/// Where previews of photographs outside sessions live (the app's cache
/// folder, as Lightroom keeps previews beside its catalog); set at start-up.
/// Unset (tests, headless tools), such photographs have no proxies.
static OUTSIDE_SESSIONS: OnceLock<PathBuf> = OnceLock::new();

pub fn set_outside_sessions_dir(dir: PathBuf) {
    let _ = OUTSIDE_SESSIONS.set(dir);
}

/// The previews folder for `source` and the file stem of its previews:
/// inside a session named after its path in the session, so a moved session
/// keeps its proxies; elsewhere after its absolute path.
fn location(source: &Path) -> Option<(PathBuf, String)> {
    location_with(source, OUTSIDE_SESSIONS.get().map(PathBuf::as_path))
}

fn location_with(source: &Path, outside: Option<&Path>) -> Option<(PathBuf, String)> {
    if let Some(root) = session_root(source) {
        let relative = source.strip_prefix(&root).ok()?;
        return Some((
            root.join(".cache").join("previews"),
            file_stem_for(&relative.to_string_lossy()),
        ));
    }
    let dir = outside?;
    Some((dir.to_path_buf(), file_stem_for(&source.to_string_lossy())))
}

/// The file stem of the previews of the photograph `source_label` names
/// (its path in the session, or its absolute path outside sessions). The
/// label is first spelled with the platform's own separator, so one path
/// written with `/` and with `\` (both separators on Windows) names the
/// same previews; on macOS and Linux this changes nothing.
fn file_stem_for(label: &str) -> String {
    let spelled = Path::new(label).components().collect::<PathBuf>();
    blake3::hash(spelled.as_os_str().as_encoded_bytes()).to_hex()[..32].to_string()
}

/// How a proxy header names `source`: its path inside its session (so a
/// moved session still finds it), else its absolute path.
fn source_label(source: &Path) -> String {
    session_root(source)
        .and_then(|root| source.strip_prefix(root).ok().map(Path::to_path_buf))
        .unwrap_or_else(|| source.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// The photograph a proxy in `dir` was made from, by its header's label: a
/// relative label lies in the session two levels above `dir`
/// (`<session>/.cache/previews`).
fn labelled_source(dir: &Path, label: &str) -> Option<PathBuf> {
    let path = Path::new(label);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    Some(dir.parent()?.parent()?.join(path))
}

/// Whether a header label names the proxy file at `path` (its file stem is
/// the label's hash, as `location` names it).
fn labels_file(label: &str, path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.split('.').next() == Some(file_stem_for(label).as_str()))
}

/// The previews folder of photographs outside sessions, once set.
pub fn outside_sessions_dir() -> Option<PathBuf> {
    OUTSIDE_SESSIONS.get().cloned()
}

/// The previews folder holding the previews of the photographs in `folder`.
pub fn previews_dir_for_folder(folder: &Path) -> Option<PathBuf> {
    location(&folder.join("_")).map(|(dir, _)| dir)
}

/// Where the Standard proxy of `source` lives. None without a previews
/// folder (outside sessions before start-up named one).
pub fn proxy_path(source: &Path) -> Option<PathBuf> {
    proxy_path_of(source, ProxyKind::Standard)
}

const FULL_SUFFIX: &str = ".full.rtpx";

/// Where the proxy of `kind` of `source` lives.
pub fn proxy_path_of(source: &Path, kind: ProxyKind) -> Option<PathBuf> {
    let (dir, name) = location(source)?;
    Some(dir.join(match kind {
        ProxyKind::Standard => format!("{name}.rtpx"),
        ProxyKind::Full => format!("{name}{FULL_SUFFIX}"),
    }))
}

/// The name part of the previews kept for `variant` beside the photograph's
/// own (`kept_path_of`): a hash of the variant's part of the key.
fn variant_tag(variant: DecodeVariant) -> String {
    blake3::hash(variant_part(variant).as_bytes()).to_hex()[..16].to_string()
}

/// Whether `tag` is one `variant_tag` makes (a header's `kept` list names
/// files only by such tags).
fn is_variant_tag(tag: &str) -> bool {
    tag.len() == 16 && tag.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Where the preview of `kind` of `source` kept for the decode variant
/// `tag` lives (PXR1): beside its own preview, `<stem>.<tag>.rtpx` or
/// `<stem>.<tag>.full.rtpx`. The photograph's own preview (`proxy_path_of`)
/// holds the variant it was last made for, usually its master's; when a
/// decode-variant bump or a new edit makes it for another variant while a
/// saved recipe (the master's or a virtual copy's) still asks for the old
/// one, the old preview is kept here (`keep_superseded`), so that recipe
/// still opens offline. Cache limits, expiry and clearing count these files
/// like the others (their names end alike).
fn kept_path_for_tag(source: &Path, kind: ProxyKind, tag: &str) -> Option<PathBuf> {
    if !is_variant_tag(tag) {
        return None;
    }
    let (dir, name) = location(source)?;
    Some(dir.join(preview_name(&name, kind, Some(tag))))
}

fn kept_path_of(source: &Path, kind: ProxyKind, variant: DecodeVariant) -> Option<PathBuf> {
    kept_path_for_tag(source, kind, &variant_tag(variant))
}

/// The file name of the preview of `kind` named `stem` (`location`), or of
/// the one kept beside it for the variant `tag`.
fn preview_name(stem: &str, kind: ProxyKind, tag: Option<&str>) -> String {
    let stem = match tag {
        Some(tag) => format!("{stem}.{tag}"),
        None => stem.to_string(),
    };
    match kind {
        ProxyKind::Standard => format!("{stem}.rtpx"),
        ProxyKind::Full => format!("{stem}{FULL_SUFFIX}"),
    }
}

/// The photograph's file stem, kind and variant tag of a kept preview's
/// file name (`kept_path_for_tag`); None for any other name.
fn kept_name(name: &str) -> Option<(&str, ProxyKind, &str)> {
    let (rest, kind) = match name.strip_suffix(FULL_SUFFIX) {
        Some(rest) => (rest, ProxyKind::Full),
        None => (name.strip_suffix(".rtpx")?, ProxyKind::Standard),
    };
    let (stem, tag) = rest.rsplit_once('.')?;
    (is_variant_tag(tag) && !stem.contains('.')).then_some((stem, kind, tag))
}

/// The previews kept for other decode variants in previews folders, by
/// the photograph's file stem: each folder is listed once, so work on many
/// photographs reads a folder of thousands of previews once, not once each.
#[derive(Default)]
pub struct KeptIndex {
    folders: HashMap<PathBuf, HashMap<String, Vec<(ProxyKind, String)>>>,
}

impl KeptIndex {
    fn folder(&mut self, dir: &Path) -> &mut HashMap<String, Vec<(ProxyKind, String)>> {
        self.folders.entry(dir.to_path_buf()).or_insert_with(|| {
            let mut kept: HashMap<String, Vec<(ProxyKind, String)>> = HashMap::new();
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let name = entry.file_name();
                if let Some((stem, kind, tag)) = name.to_str().and_then(kept_name)
                    && entry.file_type().is_ok_and(|t| t.is_file())
                {
                    kept.entry(stem.to_string())
                        .or_default()
                        .push((kind, tag.to_string()));
                }
            }
            kept
        })
    }

    /// The tags of the previews of `kind` kept in `dir` for the photograph
    /// whose previews are named `stem`.
    fn tags(&mut self, dir: &Path, stem: &str, kind: ProxyKind) -> Vec<String> {
        self.folder(dir)
            .get(stem)
            .into_iter()
            .flatten()
            .filter(|(k, _)| *k == kind)
            .map(|(_, tag)| tag.clone())
            .collect()
    }

    /// Notes that the kept preview `tag` of `kind` moved from `from` to `to`
    /// (folder and stem each).
    fn moved(&mut self, from: (&Path, &str), to: (&Path, &str), kind: ProxyKind, tag: &str) {
        if let Some(list) = self.folder(from.0).get_mut(from.1) {
            list.retain(|(k, t)| !(*k == kind && t == tag));
        }
        self.folder(to.0)
            .entry(to.1.to_string())
            .or_default()
            .push((kind, tag.to_string()));
    }
}

/// The previews of `kind` of `source` that may hold `recipe`'s decode
/// variant (None: the master's), in the order they are tried (each header
/// then decides, as for its own preview): online the photograph's own, then
/// those kept for the variants the recipe may ask for in any frame of the
/// RAW, looked up only when the caller goes on. Offline first those made
/// for exactly the recipe's variant; the others (the own one may stand for
/// the recipe only because the master asks for the same variant now and its
/// frame fits) only when no preview of either kind was made for it exactly,
/// so an exact Standard preview wins over a 1:1 one of another variant.
fn preview_paths<'a>(
    source: &'a Path,
    kind: ProxyKind,
    recipe: Option<&'a Value>,
) -> Box<dyn Iterator<Item = PathBuf> + 'a> {
    let own = proxy_path_of(source, kind);
    // Without a preview of this kind there is nothing to try either way, and
    // asking whether the original is available opens it (GRD2: four opens
    // per Library tile lookup, 18 ms each on a Wi-Fi share). The kept ones
    // are looked for only when the photograph's own is missing, as callers
    // go on to them then.
    let kept = match &own {
        Some(own) if own.is_file() => None,
        _ => Some(kept_paths(source, kind, recipe)),
    };
    if kept.as_ref().is_some_and(Vec::is_empty) {
        return Box::new(std::iter::empty());
    }
    if source_available(source) {
        return Box::new(
            own.into_iter().chain(
                std::iter::once_with(move || {
                    kept.unwrap_or_else(|| kept_paths(source, kind, recipe))
                })
                .flatten(),
            ),
        );
    }
    let master;
    let recipe = match recipe {
        Some(recipe) => recipe,
        None => {
            master = master_recipe(source);
            &master
        }
    };
    let of_kind = |kind| {
        let mut paths: Vec<PathBuf> = proxy_path_of(source, kind).into_iter().collect();
        paths.extend(kept_paths(source, kind, Some(recipe)));
        let (exact, others): (Vec<_>, Vec<_>) = paths
            .into_iter()
            .filter_map(|path| Some((read_header(&path)?, path)))
            .partition(|(header, _)| made_for_exactly(header, source, kind, recipe));
        (exact, others)
    };
    let (exact, mut others) = of_kind(kind);
    // A preview of the other size made for the recipe hides the others only
    // when it can open in their place: as recent an engine, the same file
    // and the decoder settings they were made with (the current ones, or
    // they cannot open either).
    if exact.is_empty() {
        let (other_exact, _) = of_kind(other_kind(kind));
        others.retain(|(fallback, _)| {
            !other_exact.iter().any(|(exact, _)| {
                exact.key.engine <= ENGINE_VERSION
                    && decoder_settings(&exact.key.decoder)
                        == decoder_settings(&fallback.key.decoder)
                    && file_stamp(source)
                        .is_none_or(|stamp| stamp == (exact.key.file_size, exact.key.modified_ns))
            })
        });
    }
    Box::new(
        exact
            .into_iter()
            .chain(others)
            .map(|(_, path)| path)
            .collect::<Vec<_>>()
            .into_iter(),
    )
}

fn kept_paths(source: &Path, kind: ProxyKind, recipe: Option<&Value>) -> Vec<PathBuf> {
    let master;
    let recipe = match recipe {
        Some(recipe) => recipe,
        None => {
            master = master_recipe(source);
            &master
        }
    };
    let source_str = source.to_string_lossy();
    let mut paths: Vec<PathBuf> = Vec::new();
    for frame in 0..=source_frame::VERSION {
        let variant = crate::image_loader::decode_variant_for_frame(recipe, &source_str, frame);
        if let Some(path) = kept_path_of(source, kind, variant)
            && !paths.contains(&path)
            && path.is_file()
        {
            paths.push(path);
        }
    }
    paths
}

/// Whether the RAW itself can be read now: it can be opened and is not a
/// cloud file waiting to be downloaded (reading that starts the download).
/// Otherwise the photograph is offline and opens on its proxies.
pub fn source_available(source: &Path) -> bool {
    let known = AVAILABILITY.with(|known| {
        known
            .borrow()
            .as_ref()
            .and_then(|known| known.get(source).copied())
    });
    if let Some(available) = known {
        return available;
    }
    let available =
        !crate::file_management::is_cloud_placeholder(source) && source_readable(source);
    AVAILABILITY.with(|known| {
        if let Some(known) = known.borrow_mut().as_mut() {
            known.insert(source.to_path_buf(), available);
        }
    });
    available
}

thread_local! {
    /// Inside `with_availability_kept`: each original's `source_available`.
    static AVAILABILITY: std::cell::RefCell<Option<HashMap<PathBuf, bool>>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `f` with `source_available` asked once per original: one Library
/// tile lookup computes several keys, each of which may ask it, and each
/// answer opens the RAW (GRD2: 18 ms on a Wi-Fi share). The outermost scope
/// drops the answers at its end.
pub(crate) fn with_availability_kept<R>(f: impl FnOnce() -> R) -> R {
    struct Scope(bool);
    impl Drop for Scope {
        fn drop(&mut self) {
            if self.0 {
                AVAILABILITY.with(|known| known.borrow_mut().take());
            }
        }
    }
    let _scope = Scope(AVAILABILITY.with(|known| {
        let mut known = known.borrow_mut();
        let outermost = known.is_none();
        if outermost {
            *known = Some(HashMap::new());
        }
        outermost
    }));
    f()
}

/// Whether the RAW exists and can be opened (a cloud file not downloaded
/// yet can: reading it downloads it).
pub fn source_readable(source: &Path) -> bool {
    #[cfg(test)]
    SOURCE_OPENS.with(|opens| opens.set(opens.get() + 1));
    source.is_file() && fs::File::open(source).is_ok()
}

#[cfg(test)]
thread_local! {
    /// How often this thread asked `source_readable` (it opens the file).
    pub(crate) static SOURCE_OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A hash of the size and the first and last 256 KiB of `source`.
fn content_sample(source: &Path) -> Option<String> {
    use std::io::{Seek, SeekFrom};
    const PART: u64 = 256 * 1024;
    let mut file = fs::File::open(source).ok()?;
    let len = file.metadata().ok()?.len();
    let mut hasher = blake3::Hasher::new();
    hasher.update(&len.to_le_bytes());
    let mut buffer = vec![0u8; PART.min(len) as usize];
    file.read_exact(&mut buffer).ok()?;
    hasher.update(&buffer);
    if len > PART {
        let tail = PART.min(len - PART);
        file.seek(SeekFrom::Start(len - tail)).ok()?;
        buffer.resize(tail as usize, 0);
        file.read_exact(&mut buffer).ok()?;
        hasher.update(&buffer);
    }
    Some(hasher.finalize().to_hex()[..32].to_string())
}

/// Whether a stored proxy of `source` may stand for `wanted` before it is
/// read (`header_stands_for` decides on the proxy read): the master's
/// variant, or any while the RAW is offline.
pub fn may_stand_for_variant(source: &Path, wanted: DecodeVariant) -> bool {
    // A film negative converts from the full sensor-linear camera-RGB decode,
    // never a reduced proxy while the source is available.
    if wanted.raw_transmission && source_available(source) {
        return false;
    }
    !source_available(source)
        || wanted == crate::image_loader::stored_decode_variant(&source.to_string_lossy())
}

fn master_recipe(source: &Path) -> Value {
    let (_, sidecar) = crate::file_management::parse_virtual_path(&source.to_string_lossy());
    crate::exif_processing::load_sidecar(&sidecar).adjustments
}

/// The master's recipe when its sidecar is here: None when it is a cloud
/// file not downloaded, which is not read for a comparison (reading it would
/// download it).
fn master_recipe_here(source: &Path) -> Option<Value> {
    let (_, sidecar) = crate::file_management::parse_virtual_path(&source.to_string_lossy());
    // A library's own record of the edit is read first and needs no file.
    (!crate::file_management::is_cloud_placeholder(&sidecar)
        || crate::session_bridge::read_editor_sidecar(&sidecar).is_some())
    .then(|| crate::exif_processing::load_sidecar(&sidecar).adjustments)
}

/// Compatibility from the preview headers (the photograph's own, then those
/// kept for other decode variants). None when no header can be read. This
/// does not register facts for offline rendering.
pub fn stands_for(source: &Path, recipe: &Value, kind: ProxyKind) -> Option<bool> {
    let offline = !source_available(source);
    // Offline the master's recipe is only needed (and read) for a preview
    // not made for exactly this recipe's variant, and not from a cloud file.
    let mut master: Option<Option<Value>> = None;
    first_answer(preview_paths(source, kind, Some(recipe)), |header| {
        if offline && made_for_exactly(header, source, kind, recipe) {
            return Some(true);
        }
        let master = master
            .get_or_insert_with(|| match offline {
                true => master_recipe_here(source),
                false => Some(master_recipe(source)),
            })
            .as_ref()?;
        Some(header_stands_for(
            header, source, kind, recipe, master, offline,
        ))
    })
    // Its own preview, not tried (offline a preview of the other kind was
    // made for exactly this recipe) or not decidable: it does not stand for it.
    .or_else(|| {
        proxy_path_of(source, kind)
            .and_then(|path| read_header(&path))
            .map(|_| false)
    })
}

/// `Some(true)` from the first of `paths` whose header `fits`, else the
/// answer of the first readable one (None without any).
fn first_answer(
    paths: impl Iterator<Item = PathBuf>,
    mut fits: impl FnMut(&Header) -> Option<bool>,
) -> Option<bool> {
    let mut first = None;
    for path in paths {
        let Some(header) = read_header(&path) else {
            continue;
        };
        match fits(&header) {
            Some(true) => return Some(true),
            answer => first = first.or(answer),
        }
    }
    first
}

/// Standard proxy compatibility from its header and local recipes. With
/// an evicted master sidecar, the grid keeps the older tile.
pub(crate) fn stands_for_by_recipe(source: &Path, recipe: &Value) -> Option<bool> {
    first_answer(
        preview_paths(source, ProxyKind::Standard, Some(recipe)),
        |header| standard_recipe_fits(header, source, recipe),
    )
}

fn standard_recipe_fits(header: &Header, source: &Path, recipe: &Value) -> Option<bool> {
    let (_, sidecar) = crate::file_management::parse_virtual_path(&source.to_string_lossy());
    if crate::file_management::is_cloud_placeholder(&sidecar) {
        return None;
    }
    let master = crate::exif_processing::load_sidecar(&sidecar).adjustments;
    Some(header_stands_for(
        header,
        source,
        ProxyKind::Standard,
        recipe,
        &master,
        !source_available(source),
    ))
}

/// The key a proxy of `source` made now from a decode for `variant` would
/// carry.
pub fn current_key(
    source: &Path,
    settings: &AppSettings,
    variant: DecodeVariant,
) -> Option<ProxyKey> {
    let (file_size, modified_ns) = file_stamp(source)?;
    Some(ProxyKey {
        file_size,
        modified_ns,
        decoder: decoder_key(settings, variant),
        engine: ENGINE_VERSION,
    })
}

/// The size and modification time (ns) of the file at `source`, as a
/// `ProxyKey` records them.
fn file_stamp(source: &Path) -> Option<(u64, u128)> {
    let meta = fs::metadata(source).ok()?;
    let modified_ns = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((meta.len(), modified_ns))
}

/// The decoder settings that change the decoded pixels, and the decode
/// variant (`image_loader::load_base_image_from_bytes_for`): the multi-scale
/// colour noise filter (no decode-time chroma clean-up) and, appended only
/// when set so earlier proxies keep their key, the second or the isolation
/// dead-photosite test (with or without its texture rules), a frame other than version 0's (`source_frame`),
/// the unbiased blacks (`BlackLevels::Unbiased`, `UnbiasedBorder`,
/// `UnbiasedWide`), the ratio
/// highlight rebuild (`HighlightRebuild::Ratios`) and a DNG lens warp of
/// the camera planes (`WarpPlanes::Camera`).
fn decoder_key(settings: &AppSettings, variant: DecodeVariant) -> String {
    crate::image_loader::decode_preferences(settings) + &variant_part(variant)
}

/// The decode variant's part of a proxy key's `decoder` (`decoder_key`).
fn variant_part(variant: DecodeVariant) -> String {
    let key = format!(";cnrms={}", u8::from(variant.multiscale));
    let key = match variant.dead_test {
        DeadTest::SameColour => key,
        DeadTest::Adjacent => key + ";dead=adjacent",
        DeadTest::Isolated => key + ";dead=isolated",
        DeadTest::IsolatedTexture => key + ";dead=texture",
        DeadTest::IsolatedBlack => key + ";dead=black",
        DeadTest::IsolatedCross => key + ";dead=cross",
        DeadTest::IsolatedMedian => key + ";dead=median",
    };
    let key = if variant.frame > 0 {
        format!("{key};frame={}", variant.frame)
    } else {
        key
    };
    let key = match variant.black {
        BlackLevels::Clipped => key,
        BlackLevels::Unbiased => key + ";black=unbiased",
        BlackLevels::UnbiasedBorder => key + ";black=border",
        BlackLevels::UnbiasedWide => key + ";black=wide",
    };
    let key = if variant.highlights == HighlightRebuild::Ratios {
        key + ";highlights=ratios"
    } else {
        key
    };
    let key = if variant.warp_planes == WarpPlanes::Camera {
        key + ";warp=camera"
    } else {
        key
    };
    if variant.raw_transmission {
        key + ";tx=1"
    } else {
        key
    }
}

/// The decoder settings part of a proxy key's `decoder` (without the decode
/// variant `decoder_key` appends).
fn decoder_settings(decoder: &str) -> &str {
    decoder.split(";cnrms=").next().unwrap_or(decoder)
}

/// The decode variant a proxy key's `decoder` part was made for (the
/// inverse of `decoder_key`'s variant fields).
pub(crate) fn variant_of_key(decoder: &str) -> DecodeVariant {
    DecodeVariant {
        multiscale: decoder.contains(";cnrms=1"),
        dead_test: if decoder.contains(";dead=median") {
            DeadTest::IsolatedMedian
        } else if decoder.contains(";dead=cross") {
            DeadTest::IsolatedCross
        } else if decoder.contains(";dead=black") {
            DeadTest::IsolatedBlack
        } else if decoder.contains(";dead=texture") {
            DeadTest::IsolatedTexture
        } else if decoder.contains(";dead=isolated") {
            DeadTest::Isolated
        } else if decoder.contains(";dead=adjacent") {
            DeadTest::Adjacent
        } else {
            DeadTest::SameColour
        },
        frame: decoder
            .split_once(";frame=")
            .and_then(|(_, frame)| frame.split(';').next()?.parse().ok())
            .unwrap_or(0),
        black: if decoder.contains(";black=wide") {
            BlackLevels::UnbiasedWide
        } else if decoder.contains(";black=border") {
            BlackLevels::UnbiasedBorder
        } else if decoder.contains(";black=unbiased") {
            BlackLevels::Unbiased
        } else {
            BlackLevels::Clipped
        },
        highlights: if decoder.contains(";highlights=ratios") {
            HighlightRebuild::Ratios
        } else {
            HighlightRebuild::Offsets
        },
        warp_planes: if decoder.contains(";warp=camera") {
            WarpPlanes::Camera
        } else {
            WarpPlanes::Output
        },
        raw_transmission: decoder.contains(";tx=1"),
    }
}

fn unframed(recipe: &Value) -> bool {
    rawtonic_engine::image_processing::is_new_recipe(recipe)
        && recipe.get(source_frame::KEY).is_none()
}

/// Compare against the effective frame recorded with the proxy. Different
/// recipe frame versions can describe the same camera crop and orientation.
/// Online the cache belongs to the master variant. Offline an exact match
/// can serve a copy, and the master's variant can keep an old preview if the
/// frame fits. A never-edited photograph can take the preview's frame.
fn header_stands_for(
    header: &Header,
    source: &Path,
    kind: ProxyKind,
    recipe: &Value,
    master: &Value,
    offline: bool,
) -> bool {
    let frames = header_frames(header, source, kind);
    let variant = |recipe| wanted_variant(&frames, source, recipe);
    let made_for = variant_of_key(&header.key.decoder);
    let wanted = variant(recipe);
    let matching_frame = made_for.frame == wanted.frame;
    if offline && made_for == wanted {
        return true;
    }
    wanted == variant(master)
        && (matching_frame || (offline && unframed(recipe) && unframed(master)))
}

/// The frames of the RAW a proxy header's facts record (`source_frame`): a
/// legacy header without them takes the other preview's when it describes
/// the same original, else frame 0 only.
fn header_frames(header: &Header, source: &Path, kind: ProxyKind) -> Vec<u32> {
    if let Some(frames) = header
        .facts
        .as_ref()
        .and_then(|facts| facts.frames.clone())
        .filter(|frames| !frames.is_empty())
    {
        return frames;
    }
    let extension = source_frame::extension_of(&source.to_string_lossy());
    if !rawtonic_rawdecode::source_frame::may_change(&extension) {
        return vec![0];
    }
    // A legacy 1:1 or Standard header can use the other preview's frame
    // facts when it describes the same original.
    proxy_path_of(source, other_kind(kind))
        .and_then(|path| read_header(&path))
        .filter(|other| {
            other.key.file_size == header.key.file_size
                && other.key.modified_ns == header.key.modified_ns
        })
        .and_then(|other| other.facts?.frames)
        .filter(|frames| !frames.is_empty())
        .unwrap_or_else(|| vec![0])
}

/// The other kind of preview.
fn other_kind(kind: ProxyKind) -> ProxyKind {
    match kind {
        ProxyKind::Standard => ProxyKind::Full,
        ProxyKind::Full => ProxyKind::Standard,
    }
}

/// The decode variant `recipe` asks for on the RAW with `frames`.
fn wanted_variant(frames: &[u32], source: &Path, recipe: &Value) -> DecodeVariant {
    let source_str = source.to_string_lossy();
    let extension = source_frame::extension_of(&source_str);
    let frame = source_frame::effective_in(frames, source_frame::requested(recipe), &extension);
    crate::image_loader::decode_variant_for_frame(recipe, &source_str, frame)
}

/// Whether the preview with `header` was made for exactly the decode variant
/// `recipe` asks for (not only accepted for the master's frame).
fn made_for_exactly(header: &Header, source: &Path, kind: ProxyKind, recipe: &Value) -> bool {
    variant_of_key(&header.key.decoder)
        == wanted_variant(&header_frames(header, source, kind), source, recipe)
}

/// Whether the Standard preview a tile of the RAW `source` with `recipe` is
/// developed from keeps the image spread (facts version 27 on): only then
/// does the tile show how lowered Highlights under raised Exposure render
/// from the decode (`exposure_highlights`). A preview from before it renders
/// the pair as it did, until a decode renews it, like every measure added
/// to the facts before (airlight, block noise level); the tile's key
/// follows (`thumbnails.rs`).
pub(crate) fn standard_keeps_image_spread(source: &Path, recipe: &Value) -> bool {
    // The first preview that may show the recipe decides, as for
    // `standard_display_copy_is_stale`.
    preview_paths(source, ProxyKind::Standard, Some(recipe))
        .filter_map(|path| read_header(&path))
        .find(|header| standard_recipe_fits(header, source, recipe) != Some(false))
        .and_then(|header| header.facts)
        .is_some_and(|facts| facts.image_spread.is_some())
}

/// Check the original and decoder preferences of the selected proxy.
/// Offline the requested recipe decides which frame fits, even if the
/// master has since been edited in another frame.
fn header_is_current(
    header: &Header,
    source: &Path,
    kind: ProxyKind,
    settings: &AppSettings,
    recipe: Option<&Value>,
) -> bool {
    if !source_available(source) {
        if !(header.key.engine <= ENGINE_VERSION
            && decoder_settings(&header.key.decoder)
                == crate::image_loader::decode_preferences(settings)
            && current_key(source, settings, variant_of_key(&header.key.decoder)).is_none_or(
                |key| {
                    header.key.file_size == key.file_size
                        && header.key.modified_ns == key.modified_ns
                },
            ))
        {
            return false;
        }
        if let Some(recipe) = recipe
            && made_for_exactly(header, source, kind, recipe)
        {
            return true;
        }
        // Otherwise the master's recipe decides; for another recipe it is
        // not read from a cloud file not downloaded (that would download it).
        let Some(master) = (match recipe {
            Some(_) => master_recipe_here(source),
            None => Some(master_recipe(source)),
        }) else {
            return false;
        };
        return header_stands_for(
            header,
            source,
            kind,
            recipe.unwrap_or(&master),
            &master,
            true,
        );
    }
    let master = master_recipe(source);
    let source_str = source.to_string_lossy();
    // The frames the header's facts recorded, when they are the file's as
    // it is now (same size and time) and know every frame version: the
    // variants need no read of the file (CRD5: one per photograph with a
    // preview, 100–160 ms over a share).
    let frames = header
        .facts
        .as_ref()
        .and_then(|facts| facts.frames.as_deref())
        .filter(|frames| frames.len() == source_frame::VERSION as usize + 1)
        .filter(|_| crate::formats::is_raw_file(source))
        .filter(|_| {
            file_stamp(source).is_some_and(|(size, modified_ns)| {
                header.key.file_size == size && header.key.modified_ns == modified_ns
            })
        });
    let variant_of = |recipe: &Value| match frames {
        Some(frames) => crate::image_loader::decode_variant_for_frame(
            recipe,
            &source_str,
            source_frame::effective_with(frames, &source_str, source_frame::requested(recipe)),
        ),
        None => crate::image_loader::decode_variant(recipe, &source_str),
    };
    // The live RAW can resolve frames even for a legacy header. Recipes
    // that ask for the same frame version share it without a second probe.
    if recipe.is_some_and(|recipe| match frames {
        Some(_) => variant_of(recipe) != variant_of(&master),
        None => !crate::image_loader::decode_alike(recipe, &master, &source_str),
    }) {
        return false;
    }
    let variant = variant_of(&master);
    let Some(key) = current_key(source, settings, variant) else {
        return false;
    };
    header.key == key
        || (header.key.engine == key.engine
            && header.key.decoder == key.decoder
            && header.key.file_size == key.file_size
            && header.sample.is_some()
            && !crate::file_management::is_cloud_placeholder(source)
            && header.sample == content_sample(source))
}

/// The proxy size for a viewer preview of `preview_dim` pixels.
pub fn proxy_size_for(preview_dim: u32) -> u32 {
    PROXY_SIZES
        .into_iter()
        .find(|&size| size >= preview_dim)
        .unwrap_or(PROXY_SIZES[PROXY_SIZES.len() - 1])
}

/// The Standard proxy size for a viewer preview of `preview_dim` pixels (0:
/// not known yet), at least the size chosen in the preferences.
pub fn standard_size(preview_dim: u32, settings: &AppSettings) -> u32 {
    proxy_size_for(
        preview_dim
            .max(settings.standard_preview_size.unwrap_or(0))
            .max(PROXY_SIZES[0]),
    )
}

/// How long a 1:1 proxy may go unused before it is discarded (None: never).
pub fn full_expiry(settings: &AppSettings) -> Option<Duration> {
    match settings.discard_full_previews_days.unwrap_or(30) {
        0 => None,
        days => Some(Duration::from_secs(u64::from(days) * 24 * 3600)),
    }
}

/// A band of format 1 (half floats); written by tests only, format 1 files
/// are only read.
#[cfg(test)]
fn encode_f16_band(pixels: &[f32], width: usize) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::io::Write;
    let rows = pixels.len() / (width * 3);
    let count = pixels.len();
    let mut low = Vec::with_capacity(count);
    let mut high = Vec::with_capacity(count);
    for row in 0..rows {
        let start = row * width * 3;
        let mut previous = [0u16; 3];
        for x in 0..width {
            for (c, last) in previous.iter_mut().enumerate() {
                let bits = f16::from_f32(pixels[start + x * 3 + c]).to_bits();
                let delta = bits.wrapping_sub(*last);
                *last = bits;
                low.push(delta as u8);
                high.push((delta >> 8) as u8);
            }
        }
    }
    low.extend_from_slice(&high);
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&low).expect("writing to memory");
    encoder.finish().expect("writing to memory")
}

fn decode_f16_band(bytes: &[u8], width: usize, rows: usize) -> Option<Vec<f32>> {
    let count = width * rows * 3;
    let mut planes = Vec::with_capacity(count * 2);
    DeflateDecoder::new(bytes).read_to_end(&mut planes).ok()?;
    if planes.len() != count * 2 {
        return None;
    }
    let (low, high) = planes.split_at(count);
    let mut out = Vec::with_capacity(count);
    for row in 0..rows {
        let mut previous = [0u16; 3];
        for x in 0..width {
            let i = (row * width + x) * 3;
            for (c, last) in previous.iter_mut().enumerate() {
                let delta = low[i + c] as u16 | (high[i + c] as u16) << 8;
                *last = last.wrapping_add(delta);
                out.push(f16::from_bits(*last).to_f32());
            }
        }
    }
    Some(out)
}

/// The proxy file's bytes for `image` (already at proxy size), without a
/// content sample.
#[cfg(test)]
pub fn encode(image: &DynamicImage, full_width: u32, full_height: u32, key: ProxyKey) -> Vec<u8> {
    encode_with_sample(
        image,
        full_width,
        full_height,
        key,
        None,
        None,
        SourceData::default(),
        &|| {},
    )
}

/// What a proxy keeps of its RAW besides the pixels (see `Header`).
#[derive(Default)]
struct SourceData {
    facts: Option<SourceFacts>,
    exif: Option<HashMap<String, String>>,
    /// The header's `kept` list (not of the RAW: of the previews kept beside).
    kept: Vec<String>,
}

impl SourceData {
    /// Read from the RAW at `source` (it must be readable); `measures`:
    /// those of the decode the proxy is made from (the facts would otherwise
    /// take the last full decode's, which may be of another recipe).
    fn read(source: &Path, measures: Option<DecodeMeasures>) -> SourceData {
        let path = source.to_string_lossy();
        let exif = fs::read(source)
            .ok()
            .map(|bytes| crate::exif_processing::read_exif_data(&path, &bytes))
            .filter(|exif| !exif.is_empty());
        let mut facts = source_facts::collect(&path);
        if let Some(measures) = measures {
            facts.noise_level = measures.noise_level;
            facts.block_noise_level = measures.block_noise_level;
            facts.set_image_key(measures.image_key);
            facts.airlight = measures.airlight;
            facts.image_spread = measures.image_spread;
        }
        SourceData {
            facts: Some(facts),
            exif,
            kept: Vec::new(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_with_sample(
    image: &DynamicImage,
    full_width: u32,
    full_height: u32,
    key: ProxyKey,
    sample: Option<String>,
    source: Option<String>,
    data: SourceData,
    before_band: &(dyn Fn() + Sync),
) -> Vec<u8> {
    // Decodes are float RGB already: no copy of the whole frame (half a
    // gigabyte at 45 MP) for a 1:1 preview.
    let converted;
    let rgb = match image.as_rgb32f() {
        Some(rgb) => rgb,
        None => {
            converted = image.to_rgb32f();
            &converted
        }
    };
    let (width, height) = rgb.dimensions();
    let encoding = Encoding::Jxl;
    let rows_per_band = JXL_ROWS_PER_BAND;
    let band_len = (width * rows_per_band * 3) as usize;
    let transfer = proxy_codec::TRANSFER;
    let bands: Vec<Vec<u8>> = rgb
        .as_raw()
        .par_chunks(band_len)
        .map(|band| {
            before_band();
            proxy_codec::encode(band, width as usize, proxy_codec::DISTANCE, transfer)
                .expect("a whole number of rows")
        })
        .collect();
    let header = serde_json::to_vec(&Header {
        key,
        full_width,
        full_height,
        width,
        height,
        rows_per_band,
        sample,
        encoding,
        source,
        transfer: Some(transfer),
        facts: data.facts,
        exif: data.exif,
        display_copy: Some(DISPLAY_COPY),
        kept: data.kept,
    })
    .expect("serializable header");
    let mut out =
        Vec::with_capacity(16 + header.len() + bands.iter().map(|b| b.len() + 8).sum::<usize>());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(&header);
    for (i, band) in bands.iter().enumerate() {
        let rows = rows_per_band.min(height - i as u32 * rows_per_band);
        out.extend_from_slice(&rows.to_le_bytes());
        out.extend_from_slice(&(band.len() as u32).to_le_bytes());
        out.extend_from_slice(band);
    }
    out
}

fn read_u32(bytes: &[u8], at: &mut usize) -> Option<u32> {
    let value = u32::from_le_bytes(bytes.get(*at..*at + 4)?.try_into().ok()?);
    *at += 4;
    Some(value)
}

/// The proxy in `bytes` when it was made with `key` (else None: stale, or
/// another format version).
#[cfg(test)]
pub fn decode(bytes: &[u8], key: &ProxyKey) -> Option<Proxy> {
    let (header, at) = parse_header(bytes)?;
    (&header.key == key).then_some(())?;
    decode_bands(&bytes[at..], header)
}

/// The header of the proxy in `bytes` and where its image starts.
fn parse_header(bytes: &[u8]) -> Option<(Header, usize)> {
    if bytes.get(..4)? != MAGIC {
        return None;
    }
    let mut at = 4;
    if !READ_VERSIONS.contains(&read_u32(bytes, &mut at)?) {
        return None;
    }
    let header_len = read_u32(bytes, &mut at)? as usize;
    let mut header: Header = serde_json::from_slice(bytes.get(at..at + header_len)?).ok()?;
    // Older proxies included an inert preference in their decoder key. It
    // never changed pixels; keep those previews usable, including offline.
    if let Some(legacy) = header.key.decoder.strip_prefix("hl=")
        && let Some((_, decoder)) = legacy.split_once(';')
    {
        header.key.decoder = decoder.to_owned();
    }
    Some((header, at + header_len))
}

fn decode_bands(bytes: &[u8], header: Header) -> Option<Proxy> {
    if header.width == 0 || header.height == 0 {
        return None;
    }
    let mut at = 0;
    let mut bands = Vec::new();
    let mut rows_total = 0u32;
    while rows_total < header.height {
        let rows = read_u32(bytes, &mut at)?;
        let len = read_u32(bytes, &mut at)? as usize;
        bands.push((rows, bytes.get(at..at + len)?));
        at += len;
        rows_total += rows;
    }
    if rows_total != header.height {
        return None;
    }
    let width = header.width as usize;
    let decoded: Option<Vec<Vec<f32>>> = bands
        .par_iter()
        .map(|&(rows, data)| match header.encoding {
            Encoding::Jxl => proxy_codec::decode(
                data,
                width,
                rows as usize,
                header.transfer.unwrap_or(Transfer::Linear),
            )
            .ok(),
            Encoding::F16 => decode_f16_band(data, width, rows as usize),
        })
        .collect();
    let pixels: Vec<f32> = decoded?.concat();
    let image = Rgb32FImage::from_raw(header.width, header.height, pixels)?;
    Some(Proxy {
        image: DynamicImage::ImageRgb32F(image),
        full_width: header.full_width,
        full_height: header.full_height,
        measures: measures_of(header.facts.as_ref()),
        clamped: header.display_copy_is_stale(),
        key: header.key,
    })
}

/// Reads the Standard proxy of `source` if it exists and is current (or the
/// source is offline and it was made with the current decoder).
pub fn read(source: &Path, settings: &AppSettings) -> Option<Proxy> {
    read_kind(source, ProxyKind::Standard, settings, None)
}

/// Reads the proxy of `kind` of `source`, as `read`. Reading counts as a
/// use (automatic discarding goes by the last use). Without an explicit
/// recipe this reads for the master.
pub fn read_kind(
    source: &Path,
    kind: ProxyKind,
    settings: &AppSettings,
    recipe: Option<&Value>,
) -> Option<Proxy> {
    preview_paths(source, kind, recipe).find_map(|path| {
        let _file_use = crate::storage_fs::pin_file(&path);
        let (header, bytes) = read_preview_payload(&path, source, kind, settings, recipe)?;
        let proxy = decode_bands(&bytes, header)?;
        mark_used(&path);
        Some(proxy)
    })
}

/// The size of the current 1:1 proxy of `source` (its full decode's), read
/// from its header.
pub fn full_size(
    source: &Path,
    settings: &AppSettings,
    recipe: Option<&Value>,
) -> Option<(u32, u32)> {
    preview_paths(source, ProxyKind::Full, recipe).find_map(|path| {
        let header = read_header(&path)?;
        (header.width == header.full_width
            && header.height == header.full_height
            && header_is_current(&header, source, ProxyKind::Full, settings, recipe))
        .then_some((header.width, header.height))
    })
}

/// The full decode's size of `source` as a current preview header records
/// it (a Standard preview as well as a 1:1 proxy: both name the size of the
/// frame they were made from), read without the original.
pub fn frame_size(
    source: &Path,
    settings: &AppSettings,
    recipe: Option<&Value>,
) -> Option<(u32, u32)> {
    [ProxyKind::Full, ProxyKind::Standard]
        .into_iter()
        .find_map(|kind| {
            preview_paths(source, kind, recipe).find_map(|path| {
                let header = read_header(&path)?;
                (header.full_width > 0
                    && header.full_height > 0
                    && header_is_current(&header, source, kind, settings, recipe))
                .then_some((header.full_width, header.full_height))
            })
        })
}

/// Part of a 1:1 proxy: columns `col0..col0 + cols` of RGB rows `row0..`
/// of the full-resolution frame `width` × `height`.
pub struct ProxyRows {
    /// What the proxy read was made from (its header's key).
    pub key: ProxyKey,
    /// The measures of the decode it was made from (its facts).
    pub measures: Option<DecodeMeasures>,
    pub pixels: Vec<f32>,
    pub width: u32,
    pub height: u32,
    pub row0: u32,
    pub col0: u32,
    pub cols: u32,
}

/// Columns `cols` of rows `rows` (start, end exclusive each) of the 1:1
/// proxy of `source` when it is current, decoding only that part of the
/// bands that hold them (a zoomed multi view cell needs a few hundred rows
/// and columns, not the whole photograph). The rows returned may reach
/// beyond `rows` to the bands' edges. Reading counts as a use, as
/// `read_kind`.
pub fn read_full_rows(
    source: &Path,
    settings: &AppSettings,
    rows: (u32, u32),
    cols: (u32, u32),
    recipe: Option<&Value>,
) -> Option<ProxyRows> {
    preview_paths(source, ProxyKind::Full, recipe).find_map(|path| {
        let _file_use = crate::storage_fs::pin_file(&path);
        let (header, bytes) =
            read_preview_payload(&path, source, ProxyKind::Full, settings, recipe)?;
        let proxy = decode_rows(&bytes, header, rows, cols)?;
        mark_used(&path);
        Some(proxy)
    })
}

/// Columns `cols` of the bands of the full-resolution proxy in `bytes`
/// that hold `rows`.
fn decode_rows(
    bytes: &[u8],
    header: Header,
    (start, end): (u32, u32),
    (left, right): (u32, u32),
) -> Option<ProxyRows> {
    // Only a whole-resolution proxy has the frame's rows.
    if header.width == 0
        || header.height == 0
        || header.width != header.full_width
        || header.height != header.full_height
        || start >= end
        || end > header.height
        || left >= right
        || right > header.width
    {
        return None;
    }
    let mut at = 0;
    let mut wanted = Vec::new();
    let mut row = 0u32;
    let mut row0 = None;
    while row < header.height {
        let rows = read_u32(bytes, &mut at)?;
        let len = read_u32(bytes, &mut at)? as usize;
        let data = bytes.get(at..at + len)?;
        at += len;
        if rows == 0 {
            return None;
        }
        if row + rows > start && row < end {
            row0.get_or_insert(row);
            wanted.push((rows, data));
        }
        row += rows;
        if row >= end {
            break;
        }
    }
    let width = header.width as usize;
    let columns = (left as usize, (right - left) as usize);
    let decoded: Option<Vec<Vec<f32>>> = wanted
        .par_iter()
        .map(|&(rows, data)| match header.encoding {
            Encoding::Jxl => proxy_codec::decode_columns(
                data,
                width,
                rows as usize,
                header.transfer.unwrap_or(Transfer::Linear),
                columns,
            )
            .ok(),
            Encoding::F16 => {
                let band = decode_f16_band(data, width, rows as usize)?;
                Some(
                    band.chunks_exact(width * 3)
                        .flat_map(|row| &row[columns.0 * 3..(columns.0 + columns.1) * 3])
                        .copied()
                        .collect(),
                )
            }
        })
        .collect();
    Some(ProxyRows {
        measures: measures_of(header.facts.as_ref()),
        key: header.key.clone(),
        pixels: decoded?.concat(),
        width: header.width,
        height: header.height,
        row0: row0?,
        col0: left,
        cols: right - left,
    })
}

/// Lets the rendering of the offline `source` use the facts its preview
/// keeps of the RAW (source_facts), so it renders as it did online.
/// Previews made before they were kept render without them.
fn register_facts(source: &Path, header: &Header) {
    let path = source.to_string_lossy();
    match &header.facts {
        Some(facts) => {
            let mut facts = facts.clone();
            // The base look of the newest facts the photo's previews keep:
            // an older 1:1 preview kept beside a rebuilt Standard one lacks
            // what later versions added (16: renderVersion 9's capture gain).
            if let Some(newer) = newest_base_look(source, facts.version) {
                facts.base_look = Some(newer);
            }
            // Likewise the airlight (facts version 22, Dehaze version 3) and
            // the block noise level (24, luminance noise version 3).
            if facts.airlight.is_none() {
                facts.airlight = newest_measure(source, |facts| facts.airlight);
            }
            // Only from a preview of the same decode: its sample noise level
            // (measured on the same pixels) is the same, bit for bit.
            if facts.block_noise_level.is_none() && facts.noise_level.is_some() {
                let level = facts.noise_level;
                facts.block_noise_level = newest_measure(source, |other| {
                    other
                        .block_noise_level
                        .filter(|_| other.noise_level.map(f32::to_bits) == level.map(f32::to_bits))
                });
            }
            // Likewise the image spread (27, lowered Highlights under raised
            // Exposure): of the same decode, told by its image key.
            if facts.image_spread.is_none() && facts.image_key.is_some() {
                let bits = |facts: &SourceFacts| {
                    facts.measured_image_key().map(|key| key.map(f32::to_bits))
                };
                let key = bits(&facts);
                facts.image_spread = newest_measure(source, |other| {
                    other.image_spread.filter(|_| bits(other) == key)
                });
            }
            source_facts::register(&path, facts)
        }
        None => log::info!(
            "The preview of {path} keeps no camera data (made before 2026-10-10): it renders offline without its base look and lens defaults until it is rebuilt"
        ),
    }
}

/// A decode measure (`read`) the newest facts of `source`'s previews that
/// keep it hold, if any.
fn newest_measure<T>(source: &Path, read: impl Fn(&SourceFacts) -> Option<T>) -> Option<T> {
    [ProxyKind::Full, ProxyKind::Standard]
        .into_iter()
        .filter_map(|kind| read_header(&proxy_path_of(source, kind)?)?.facts)
        .filter(|facts| read(facts).is_some())
        .max_by_key(|facts| facts.version)
        .and_then(|facts| read(&facts))
}

/// The base look of the facts of `source`'s previews newer than `version`
/// (the newest), if any.
fn newest_base_look(source: &Path, version: u32) -> Option<source_facts::StoredBaseLook> {
    [ProxyKind::Full, ProxyKind::Standard]
        .into_iter()
        .filter_map(|kind| read_header(&proxy_path_of(source, kind)?)?.facts)
        .filter(|facts| facts.version > version && facts.base_look.is_some())
        .max_by_key(|facts| facts.version)?
        .base_look
}

/// For an offline `source` (its RAW cannot be read): registers the facts
/// its previews keep (1:1 first, else Standard; first those that record
/// the file's frames, `source_frame::frames`, which older previews lack) for
/// the rendering and returns the EXIF they keep. A source that can be read uses its file:
/// anything registered for it is dropped.
pub fn prepare_offline(source: &Path) -> Option<HashMap<String, String>> {
    if source_available(source) {
        source_facts::forget(&source.to_string_lossy());
        return None;
    }
    let headers: Vec<Header> = [ProxyKind::Full, ProxyKind::Standard]
        .into_iter()
        .filter_map(|kind| read_header(&proxy_path_of(source, kind)?))
        .filter(|header| header.facts.is_some())
        .collect();
    let framed = |header: &Header| header.facts.as_ref().is_some_and(|f| f.frames.is_some());
    let header = headers
        .iter()
        .find(|header| framed(header))
        .or(headers.first())?
        .clone();
    register_facts(source, &header);
    header.exif
}

/// The camera's crops (None: not cached) and the EXIF the previews kept.
pub type CachedCamera = (
    Option<Vec<Option<rawtonic_engine::camera_crop::CameraCrop>>>,
    Option<HashMap<String, String>>,
);

/// What the previews of the RAW `source` cached of its camera (the camera's
/// crops from their facts, the EXIF), read from the preview headers only:
/// the original is not touched (a cloud file not downloaded is opened by no
/// call here) and nothing is registered for rendering. The facts that record
/// the crop (`camera_crop`, the newest of them) are used, not merely the
/// first preview's.
pub fn cached_camera(source: &Path) -> CachedCamera {
    // Only previews of this very file: its size and modification time (a
    // placeholder's metadata is there without a download) as they were when
    // the preview was made, not those of an earlier file at the same path.
    let Some(meta) = fs::metadata(source).ok() else {
        return (None, None);
    };
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    let headers: Vec<Header> = [ProxyKind::Full, ProxyKind::Standard]
        .into_iter()
        .filter_map(|kind| read_header(&proxy_path_of(source, kind)?))
        .filter(|header| {
            header.key.file_size == meta.len() && Some(header.key.modified_ns) == modified_ns
        })
        .collect();
    let path = source.to_string_lossy();
    let crops = headers
        .iter()
        .filter_map(|header| header.facts.as_ref())
        .filter(|facts| facts.camera_crop.is_some())
        .max_by_key(|facts| facts.version)
        .and_then(|facts| rawtonic_engine::camera_crop::crops_from_facts(facts, &path));
    let exif = headers.into_iter().find_map(|header| header.exif);
    (crops, exif)
}

/// The header of the proxy file at `path`, read without its image.
fn read_header(path: &Path) -> Option<Header> {
    read_header_from(&mut fs::File::open(path).ok()?)
}

fn read_header_from(file: &mut fs::File) -> Option<Header> {
    let mut head = vec![0u8; 12];
    file.read_exact(&mut head).ok()?;
    if &head[..4] != MAGIC
        || !READ_VERSIONS.contains(&u32::from_le_bytes(head[4..8].try_into().ok()?))
    {
        return None;
    }
    let header_len = u32::from_le_bytes(head[8..12].try_into().ok()?) as usize;
    if 12 + header_len as u64 > file.metadata().ok()?.len() {
        return None;
    }
    head.resize(12 + header_len, 0);
    file.read_exact(&mut head[12..]).ok()?;
    parse_header(&head).map(|(header, _)| header)
}

/// Validate before reading the pixels, using one open file in case another
/// worker replaces the preview while it is being read.
fn read_preview_payload(
    path: &Path,
    source: &Path,
    kind: ProxyKind,
    settings: &AppSettings,
    recipe: Option<&Value>,
) -> Option<(Header, Vec<u8>)> {
    let mut file = fs::File::open(path).ok()?;
    let header = read_header_from(&mut file)?;
    if !header_is_current(&header, source, kind, settings, recipe) {
        return None;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    if !source_available(source) {
        // Rendering a legacy preview can need the sibling's camera facts
        // as well, especially the frame mappings used to accept it.
        if header
            .facts
            .as_ref()
            .is_none_or(|facts| facts.frames.is_none())
            && source_facts::registered(&source.to_string_lossy()).is_none()
        {
            prepare_offline(source);
        }
        register_facts(source, &header);
    }
    Some((header, bytes))
}

/// Facts that would supply an offline tile, following the same preview
/// order and validity checks as `read_kind`. Headers predating facts use 0.
pub(crate) fn offline_standard_facts_version(
    source: &Path,
    settings: &AppSettings,
    recipe: &Value,
) -> Option<u32> {
    let kind = ProxyKind::Standard;
    preview_paths(source, kind, Some(recipe)).find_map(|path| {
        let header = read_header(&path)?;
        if source_available(source)
            || !header_is_current(&header, source, kind, settings, Some(recipe))
        {
            return None;
        }
        Some(header.facts.map_or(0, |facts| facts.version))
    })
}

/// Whether the Standard proxy's header passes the same source/engine checks
/// as `read`, without loading/decompressing its pixels.
pub(crate) fn standard_header_is_current(
    source: &Path,
    settings: &AppSettings,
    recipe: &Value,
) -> bool {
    preview_paths(source, ProxyKind::Standard, Some(recipe)).any(|path| {
        read_header(&path).is_some_and(|header| {
            header_is_current(&header, source, ProxyKind::Standard, settings, Some(recipe))
        })
    })
}

/// The long edge of the Standard proxy stored for `source`, if current
/// (made from the photograph as it is now, in the current encoding).
pub fn stored_size(source: &Path, settings: &AppSettings) -> Option<u32> {
    let header = read_header(&proxy_path(source)?)?;
    // A copy reduced before reductions kept colours beyond sRGB is made again
    // once the RAW can be decoded (a view or a build does); offline it is all
    // there is (`read` serves it either way).
    (header.is_current_encoding()
        && header_is_current(&header, source, ProxyKind::Standard, settings, None)
        && !(header.display_copy_is_stale() && source_available(source)))
    .then_some(header.width.max(header.height))
}

/// Whether the Standard proxy of `source` is a reduced copy that clamped
/// colours beyond sRGB (`DISPLAY_COPY`): what a thumbnail developed from it
/// shows is the old display, so its key keeps the old salt until the proxy is
/// made again.
pub(crate) fn standard_display_copy_is_stale(source: &Path, recipe: &Value) -> bool {
    // The first preview that may show the recipe decides (a kept one only
    // when the photograph's own does not).
    preview_paths(source, ProxyKind::Standard, Some(recipe))
        .filter_map(|path| read_header(&path))
        .find(|header| standard_recipe_fits(header, source, recipe) != Some(false))
        .is_some_and(|header| header.display_copy_is_stale())
}

/// Whether a current 1:1 proxy of `source` is stored (in the current
/// encoding: building replaces a format 1 file).
/// What the current 1:1 proxy of `source` was made from (its header's
/// key), as reading it validates it; None without a current one.
pub fn full_key(source: &Path, settings: &AppSettings, recipe: Option<&Value>) -> Option<ProxyKey> {
    preview_paths(source, ProxyKind::Full, recipe).find_map(|path| {
        let header = read_header(&path)?;
        (header.is_current_encoding()
            && header_is_current(&header, source, ProxyKind::Full, settings, recipe))
        .then_some(header.key)
    })
}

pub fn has_full(source: &Path, settings: &AppSettings) -> bool {
    full_key(source, settings, None).is_some()
}

/// Writes the Standard proxy of `source` from its full decode, at `size` on
/// the long edge, atomically (temporary file in the same folder, then rename).
/// `variant`: the decode variant the decode was made for.
/// `measures`: the decode's (`image_loader::DecodeMeasures`).
pub fn write(
    source: &Path,
    full: &DynamicImage,
    size: u32,
    settings: &AppSettings,
    variant: DecodeVariant,
    measures: Option<DecodeMeasures>,
) -> Result<Proxy, String> {
    let (full_width, full_height) = full.dimensions();
    let reduced = if full_width.max(full_height) > size {
        crate::image_processing::resample_f32_image(full, size, size)
    } else {
        full.clone()
    };
    let key = store(
        source,
        ProxyKind::Standard,
        &reduced,
        (full_width, full_height),
        settings,
        variant,
        measures,
        &|| {},
    )?;
    Ok(Proxy {
        image: reduced,
        full_width,
        full_height,
        key,
        measures,
        clamped: false,
    })
}

/// Writes the 1:1 proxy of `source`: its whole decode, atomically (made for
/// the decode variant `variant`, as `write`).
pub fn write_full(
    source: &Path,
    full: &DynamicImage,
    settings: &AppSettings,
    variant: DecodeVariant,
    measures: Option<DecodeMeasures>,
) -> Result<(), String> {
    write_full_with(source, full, settings, variant, measures, &|| {})
}

/// `write_full`, calling `before_band` before each band is encoded (from
/// the encoding threads): it may wait, holding the encode back while more
/// urgent work runs.
pub fn write_full_with(
    source: &Path,
    full: &DynamicImage,
    settings: &AppSettings,
    variant: DecodeVariant,
    measures: Option<DecodeMeasures>,
    before_band: &(dyn Fn() + Sync),
) -> Result<(), String> {
    store(
        source,
        ProxyKind::Full,
        full,
        full.dimensions(),
        settings,
        variant,
        measures,
        before_band,
    )
    .map(|_| ())
}

#[allow(clippy::too_many_arguments)]
fn store(
    source: &Path,
    kind: ProxyKind,
    image: &DynamicImage,
    (full_width, full_height): (u32, u32),
    settings: &AppSettings,
    variant: DecodeVariant,
    measures: Option<DecodeMeasures>,
    before_band: &(dyn Fn() + Sync),
) -> Result<ProxyKey, String> {
    let path = proxy_path_of(source, kind).ok_or("No previews folder")?;
    let _file_use = crate::storage_fs::pin_file(&path);
    let key = current_key(source, settings, variant).ok_or("Source file unavailable")?;
    let sample = content_sample(source);
    fs::create_dir_all(path.parent().ok_or("No parent")?).map_err(|e| e.to_string())?;
    let mut data = SourceData::read(source, measures);
    let (kept, unused) = keep_superseded(
        source,
        kind,
        &path,
        read_header(&path).as_ref(),
        variant,
        settings,
    );
    data.kept = kept;
    let bytes = encode_with_sample(
        image,
        full_width,
        full_height,
        key.clone(),
        sample,
        Some(source_label(source)),
        data,
        before_band,
    );
    rawtonic_fs::atomic_write(&path, bytes).map_err(|e| e.to_string())?;
    // Only now: until the new preview is there, these may be all there is.
    for path in unused {
        crate::storage_fs::remove_if_unpinned(&path);
    }
    Ok(key)
}

/// The decode variants (`variant_tag`) the saved recipes of `source` ask
/// for: its master's (a never-edited photograph's: a new edit's) and those
/// of its virtual copies, by their sidecars beside it (while the photograph
/// can be read, they are what decides, `session_bridge::read_editor_sidecar`).
/// None when a sidecar is a cloud file not downloaded: it is not read (that
/// would download it), and what it asks for is not known.
fn saved_variants(source: &Path) -> Option<Vec<String>> {
    let source_str = source.to_string_lossy();
    let master = master_recipe_here(source)?;
    let mut tags = vec![variant_tag(crate::image_loader::decode_variant(
        &master,
        &source_str,
    ))];
    let (Some(dir), Some(name)) = (source.parent(), source.file_name()) else {
        return Some(tags);
    };
    let name = name.to_string_lossy();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        if let Some((photo, Some(_))) = rawtonic_metadata::photo_ref::sidecar_name_parts(&file_name)
            && photo == name
        {
            let sidecar = entry.path();
            if crate::file_management::is_cloud_placeholder(&sidecar) {
                return None;
            }
            let recipe = crate::exif_processing::load_sidecar(&sidecar).adjustments;
            let tag = variant_tag(crate::image_loader::decode_variant(&recipe, &source_str));
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
    }
    Some(tags)
}

/// Before the preview of `kind` at `path` (`previous` its header) is
/// replaced by one made for `variant`: keeps it at `kept_path_of` (a hard
/// link, else a copy; the file at `path` stays until the new one replaces
/// it atomically) when a saved recipe of `source` still asks for its decode
/// variant and it would still open offline (same file, decoder settings and
/// no newer engine), so that recipe keeps a preview while the RAW is
/// offline (PXR1). Previews kept before (those `previous` lists and those
/// found beside it) stay while a saved recipe asks for them; the others,
/// and a kept one of `variant` itself (the new preview replaces it), are
/// returned to be removed once the new preview is there. When what a saved
/// recipe asks for is not known (`saved_variants`), everything is kept.
/// Returns the kept variants' tags for the new header and the files to
/// remove.
fn keep_superseded(
    source: &Path,
    kind: ProxyKind,
    path: &Path,
    previous: Option<&Header>,
    variant: DecodeVariant,
    settings: &AppSettings,
) -> (Vec<String>, Vec<PathBuf>) {
    let old = previous.map(|previous| variant_of_key(&previous.key.decoder));
    let superseded = previous.is_some_and(|previous| {
        old != Some(variant)
            && previous.key.engine <= ENGINE_VERSION
            && decoder_settings(&previous.key.decoder)
                == crate::image_loader::decode_preferences(settings)
            && (file_stamp(source) == Some((previous.key.file_size, previous.key.modified_ns))
                || (previous.sample.is_some() && previous.sample == content_sample(source)))
    });
    let mut tags: Vec<String> = previous
        .map(|previous| previous.kept.clone())
        .unwrap_or_default();
    // Without a preview of its own (it went first: a 1:1 expiry, the
    // Standard limit; or a photograph's first preview) no header says what
    // is kept beside it: the folder is looked at.
    let hinted = !tags.is_empty() || previous.is_none();
    if !hinted && !superseded {
        return (Vec::new(), Vec::new());
    }
    tags.retain(|tag| is_variant_tag(tag));
    if let Some((dir, stem)) = location(source) {
        tags.extend(KeptIndex::default().tags(&dir, &stem, kind));
    }
    if tags.is_empty() && !superseded {
        return (Vec::new(), Vec::new());
    }
    let asked = saved_variants(source);
    let asks = |tag: &String| asked.as_ref().is_none_or(|asked| asked.contains(tag));
    let new_tag = variant_tag(variant);
    let old_tag = old.map(variant_tag);
    if superseded
        && let (Some(old), Some(old_tag)) = (old, old_tag)
        && asks(&old_tag)
        && let Some(to) = kept_path_of(source, kind, old)
    {
        // An older one of that variant gives way to this newer one; one
        // being read stays (neither the link nor the copy replaces a file).
        crate::storage_fs::remove_if_unpinned(&to);
        if let Err(e) = fs::hard_link(path, &to)
            .or_else(|_| fs::read(path).and_then(|bytes| write_new(&to, &bytes)))
            && !to.is_file()
        {
            log::warn!(
                "The preview of {} for its older recipe could not be kept: {e}",
                source.display()
            );
        }
        tags.push(old_tag);
    }
    tags.sort();
    tags.dedup();
    let mut unused = Vec::new();
    tags.retain(|tag| {
        let Some(kept) = kept_path_for_tag(source, kind, tag) else {
            return false;
        };
        if *tag != new_tag && asks(tag) {
            return kept.is_file();
        }
        unused.push(kept);
        false
    });
    (tags, unused)
}

/// Records a use of the proxy file at `path` in its modification time (its
/// content is not touched).
fn mark_used(path: &Path) {
    mark_used_at(path, SystemTime::now());
}

fn mark_used_at(path: &Path, time: SystemTime) {
    if let Ok(file) = fs::File::options().append(true).open(path) {
        let _ = file.set_modified(time);
    }
}

/// Test-only disk counters for preview retention policy checks.
#[cfg(test)]
#[derive(Debug, Default, Clone, PartialEq)]
struct PreviewUsage {
    pub standard_count: u64,
    pub standard_bytes: u64,
    pub full_count: u64,
    pub full_bytes: u64,
}

fn proxy_files(dir: &Path) -> impl Iterator<Item = (PathBuf, ProxyKind, fs::Metadata)> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = if name.ends_with(FULL_SUFFIX) {
                ProxyKind::Full
            } else if name.ends_with(".rtpx") {
                ProxyKind::Standard
            } else {
                return None;
            };
            let meta = fs::symlink_metadata(entry.path())
                .ok()
                .filter(fs::Metadata::is_file)?;
            Some((entry.path(), kind, meta))
        })
}

/// Test-only counters for preview retention policy checks.
#[cfg(test)]
fn usage(dir: &Path) -> PreviewUsage {
    let mut usage = PreviewUsage::default();
    for (_, kind, meta) in proxy_files(dir) {
        match kind {
            ProxyKind::Standard => {
                usage.standard_count += 1;
                usage.standard_bytes += meta.len();
            }
            ProxyKind::Full => {
                usage.full_count += 1;
                usage.full_bytes += meta.len();
            }
        }
    }
    usage
}

/// Removes the previews of the kinds in `kinds` from `dir`; with
/// `unused_for`, only those not used for that long. Returns how many went.
pub fn discard(dir: &Path, kinds: &[ProxyKind], unused_for: Option<Duration>) -> usize {
    let now = SystemTime::now();
    proxy_files(dir)
        .filter(|(_, kind, meta)| {
            kinds.contains(kind)
                && unused_for.is_none_or(|age| {
                    meta.modified()
                        .ok()
                        .and_then(|used| now.duration_since(used).ok())
                        .is_some_and(|idle| idle >= age)
                })
        })
        .filter(|(path, _, _)| crate::storage_fs::remove_if_unpinned(path))
        .count()
}

/// The previews of `kind` of `source`: its own and those kept beside it for
/// other decode variants (`kept_path_for_tag`, found by their names, so
/// also when its own preview went first), each with its variant tag.
fn own_and_kept(
    source: &Path,
    kind: ProxyKind,
    index: &mut KeptIndex,
) -> Vec<(PathBuf, Option<String>)> {
    let Some((dir, stem)) = location(source) else {
        return Vec::new();
    };
    let kept = index.tags(&dir, &stem, kind);
    std::iter::once((dir.join(preview_name(&stem, kind, None)), None))
        .chain(
            kept.into_iter()
                .map(|tag| (dir.join(preview_name(&stem, kind, Some(&tag))), Some(tag))),
        )
        .collect()
}

/// Removes the previews of the kinds in `kinds` of `source` (those kept
/// for other decode variants too).
#[cfg(test)]
fn discard_source(source: &Path, kinds: &[ProxyKind]) -> usize {
    discard_sources([source], kinds)
}

/// Removes the previews of the kinds in `kinds` of each of `sources` (those
/// kept for other decode variants too), listing each previews folder once.
/// Returns how many files went.
pub fn discard_sources<'a>(
    sources: impl IntoIterator<Item = &'a Path>,
    kinds: &[ProxyKind],
) -> usize {
    let mut index = KeptIndex::default();
    let mut removed = 0;
    for source in sources {
        for &kind in kinds {
            removed += own_and_kept(source, kind, &mut index)
                .iter()
                .filter(|(path, _)| crate::storage_fs::remove_if_unpinned(path))
                .count();
        }
    }
    removed
}

/// Moves the previews of `from` (with those kept for other decode
/// variants) to where those of `to` live (a relinked photograph keeps its
/// previews). Only preview files move, each without
/// replacing one already there; a moved file's header then names `to`
/// (the size limit tells offline photographs by it). Returns how many moved.
pub fn carry_over(from: &Path, to: &Path) -> usize {
    carry_over_all([(from, to)])
}

/// `carry_over` for each pair of `moves` in turn, listing each previews
/// folder once.
pub fn carry_over_all<'a>(moves: impl IntoIterator<Item = (&'a Path, &'a Path)>) -> usize {
    let mut index = KeptIndex::default();
    let mut moved = 0;
    for (from, to) in moves {
        let (Some(old_at), Some(new_at)) = (location(from), location(to)) else {
            continue;
        };
        for kind in [ProxyKind::Standard, ProxyKind::Full] {
            for (old, tag) in own_and_kept(from, kind, &mut index) {
                let new = new_at.0.join(preview_name(&new_at.1, kind, tag.as_deref()));
                if old == new
                    || !old.is_file()
                    || !new
                        .parent()
                        .is_some_and(|dir| fs::create_dir_all(dir).is_ok())
                    || rawtonic_fs::rename_no_clobber(&old, &new).is_err()
                {
                    continue;
                }
                if let Some(tag) = &tag {
                    index.moved((&old_at.0, &old_at.1), (&new_at.0, &new_at.1), kind, tag);
                }
                if let Err(e) = relabel(&new, &source_label(to)) {
                    log::warn!("Could not relabel the preview {}: {e}", new.display());
                }
                moved += 1;
            }
        }
    }
    moved
}

/// Where a catalog keeps the Standard previews of photographs outside its
/// folder that it brought from another computer (Export as Catalog with
/// previews, G39): named as in the previews folder of photographs outside
/// sessions, which `adopt_carried` fills from it.
pub const CARRIED_PREVIEWS: &str = "carried-previews";

/// Where the Standard proxy of `source` lives when the previews of
/// photographs outside sessions are in `outside`.
#[cfg(test)]
pub(crate) fn standard_path_with(source: &Path, outside: Option<&Path>) -> Option<PathBuf> {
    let (dir, name) = location_with(source, outside)?;
    Some(dir.join(format!("{name}.rtpx")))
}

/// Copies the Standard preview of the photograph `from` (if it has one) to
/// be the Standard preview of `to`: where `to`'s previews live, or into
/// `carried` (a catalog's carried previews) for a photograph outside the
/// catalog, with those kept beside it for other decode variants (PXR1).
/// Never replaces a file; the copy's header names `to`. Returns whether a
/// preview was copied. The previews of photographs outside sessions are in
/// `outside` (`outside_sessions_dir`).
pub fn copy_standard(
    from: &Path,
    to: &Path,
    carried: Option<&Path>,
    outside: Option<&Path>,
    index: &mut KeptIndex,
) -> Result<bool, String> {
    let Some((from_dir, from_name)) = location_with(from, outside) else {
        return Ok(false);
    };
    let named = |name: &str, tag: Option<&str>| preview_name(name, ProxyKind::Standard, tag);
    let source = from_dir.join(named(&from_name, None));
    let kept = index.tags(&from_dir, &from_name, ProxyKind::Standard);
    if !source.is_file() && kept.is_empty() {
        return Ok(false);
    }
    // Carried previews are named and labelled by the photograph's absolute
    // path, as where it is not inside a library its previews are found.
    let (dir, name, label) = match carried {
        Some(dir) => {
            let label = to.to_string_lossy().into_owned();
            (dir.to_path_buf(), file_stem_for(&label), label)
        }
        None => {
            let (dir, name) = location(to).ok_or("No preview location")?;
            (dir, name, source_label(to))
        }
    };
    // Each is copied when it is there (a kept one also when the
    // photograph's own went first).
    let mut copied = false;
    for tag in std::iter::once(None).chain(kept.iter().map(|tag| Some(tag.as_str()))) {
        let from = from_dir.join(named(&from_name, tag));
        if from.is_file() {
            copied |= copy_preview(&from, &dir.join(named(&name, tag)), &label)?;
        }
    }
    Ok(copied)
}

/// Copies the preview file `source` to the new file `target` labelled
/// `label`, keeping its last use; false when `target` exists.
fn copy_preview(source: &Path, target: &Path, label: &str) -> Result<bool, String> {
    if target.exists() {
        return Ok(false);
    }
    let dir = target.parent().ok_or("No preview folder")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let used = fs::metadata(source).and_then(|m| m.modified()).ok();
    let bytes = fs::read(source).map_err(|e| e.to_string())?;
    write_new(target, &bytes).map_err(|e| e.to_string())?;
    relabel(target, label)?;
    if let Some(used) = used {
        mark_used_at(target, used);
    }
    Ok(true)
}

/// Writes `bytes` as the new file `path` (complete or not at all, never
/// replacing a file).
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    rawtonic_fs::no_clobber::persist(temp, path)?;
    Ok(())
}

/// Makes the previews a catalog carried from another computer
/// (`CARRIED_PREVIEWS` in its `.cache`) the previews of those photographs
/// here, where none are yet: hard-linked, or copied across drives. The
/// carried files stay. Returns how many were taken.
pub fn adopt_carried(catalog: &Path) -> usize {
    let (Some(outside), Ok(entries)) = (
        outside_sessions_dir(),
        fs::read_dir(catalog.join(".cache").join(CARRIED_PREVIEWS)),
    ) else {
        return 0;
    };
    let mut taken = 0;
    for entry in entries.flatten() {
        let from = entry.path();
        if from.extension().is_none_or(|e| e != "rtpx")
            || !entry.file_type().is_ok_and(|t| t.is_file())
        {
            continue;
        }
        let to = outside.join(entry.file_name());
        if to.exists() || fs::create_dir_all(&outside).is_err() {
            continue;
        }
        if fs::hard_link(&from, &to).is_ok()
            || fs::read(&from)
                .ok()
                .is_some_and(|bytes| write_new(&to, &bytes).is_ok())
        {
            taken += 1;
        }
    }
    taken
}

/// Rewrites the source label in the header of the proxy file at `path`,
/// atomically and without touching its image bytes or its format version;
/// its last-use time is kept.
fn relabel(path: &Path, label: &str) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let (mut header, image_at) = parse_header(&bytes).ok_or("Not a preview file")?;
    if header.source.as_deref() == Some(label) {
        return Ok(());
    }
    header.source = Some(label.to_string());
    let header = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(bytes.len() + header.len());
    out.extend_from_slice(&bytes[..8]);
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(&bytes[image_at..]);
    let used = fs::metadata(path).and_then(|m| m.modified()).ok();
    rawtonic_fs::atomic_write(path, out).map_err(|e| e.to_string())?;
    if let Some(used) = used {
        mark_used_at(path, used);
    }
    Ok(())
}

/// The most the Standard previews of one previews folder may take (None:
/// no limit), from the preferences (GB; unset 10, 0 no limit).
pub fn standard_limit(settings: &AppSettings) -> Option<u64> {
    match settings.standard_previews_limit_gb.unwrap_or(10) {
        0 => None,
        gb => Some(u64::from(gb) * 1_000_000_000),
    }
}

/// Keeps the Standard previews in `dir` within `limit` bytes: when they take
/// more, those used longest ago go until they take at most 90 % of it (so
/// the next writes do not each discard one). Previews of photographs whose
/// RAW cannot be read now are kept (offline, they are all there is), as
/// are those whose photograph is not known (format 1 files). A header
/// whose label does not name its file (carried over by a relink before
/// `carry_over` relabelled) says nothing about the photograph: such files
/// may go. They are made again when their photograph is opened. Returns how
/// many went.
pub fn enforce_standard_limit(dir: &Path, limit: u64) -> usize {
    let mut files: Vec<(PathBuf, u64, SystemTime)> = proxy_files(dir)
        .filter(|(_, kind, _)| *kind == ProxyKind::Standard)
        .map(|(path, _, meta)| {
            let used = meta.modified().unwrap_or(UNIX_EPOCH);
            (path, meta.len(), used)
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    if total <= limit {
        return 0;
    }
    let target = limit / 10 * 9;
    files.sort_by_key(|(_, _, used)| *used);
    let mut removed = 0;
    for (path, len, _) in files {
        if total <= target {
            break;
        }
        let evictable = read_header(&path)
            .and_then(|header| header.source)
            .is_some_and(|label| {
                !labels_file(&label, &path)
                    || labelled_source(dir, &label).is_some_and(|source| source_available(&source))
            });
        if evictable && crate::storage_fs::remove_if_unpinned(&path) {
            total -= len;
            removed += 1;
        }
    }
    removed
}

/// Proxies kept in memory: about 38 MB each at 2048 px (f32).
const PROXIES_IN_MEMORY: usize = 6;

/// Recently used proxies kept decoded in memory (the open photograph and its
/// filmstrip neighbours), so activating one needs no disk read.
#[derive(Default)]
pub struct ProxyMemory {
    entries: std::collections::VecDeque<crate::state::source::LoadedProxy>,
}

impl ProxyMemory {
    /// Keeps `proxy` (of the photograph at `path`, a virtual path) in memory.
    pub fn remember(&mut self, path: &str, proxy: Proxy) -> crate::state::source::LoadedProxy {
        let loaded = crate::state::source::LoadedProxy {
            path: path.to_string(),
            image: std::sync::Arc::new(proxy.image),
            full_width: proxy.full_width,
            full_height: proxy.full_height,
            is_raw: true,
            made_for: Some(variant_of_key(&proxy.key.decoder)),
            measures: proxy.measures,
        };
        self.insert(loaded.clone());
        loaded
    }

    /// The proxy kept for `path` when it was made for `wanted` (a recipe
    /// reset or undone since may ask for another decode variant).
    pub fn get(
        &mut self,
        path: &str,
        wanted: DecodeVariant,
    ) -> Option<crate::state::source::LoadedProxy> {
        let at = self
            .entries
            .iter()
            .position(|p| p.path == path && (!p.is_raw || p.made_for == Some(wanted)))?;
        let entry = self.entries.remove(at)?;
        self.entries.push_front(entry.clone());
        Some(entry)
    }

    pub fn insert(&mut self, proxy: crate::state::source::LoadedProxy) {
        self.entries.retain(|p| p.path != proxy.path);
        self.entries.push_front(proxy);
        self.entries.truncate(PROXIES_IN_MEMORY);
    }

    /// Forgets the proxies of the photograph at `source` and its virtual
    /// copies (their previews were discarded).
    pub fn forget_source(&mut self, source: &str) {
        self.entries.retain(|p| {
            p.path != source && !rawtonic_metadata::photo_ref::is_copy_of(&p.path, source)
        });
    }
}

/// Offline photographs whose previews show one frame of the RAW, for the
/// preview consumers' frame tests.
#[cfg(test)]
pub(crate) mod frame_fixture {
    use super::*;

    /// `A.CR3` of a session under `dir` with the stored recipe `recipe`
    /// and Standard and 1:1 previews made for frame `frame`, then taken
    /// offline (moved away).
    pub(crate) fn offline_cr3(dir: &Path, recipe: serde_json::Value, frame: u32) -> PathBuf {
        let session = dir.join("Job");
        fs::create_dir_all(session.join("Capture")).unwrap();
        fs::write(session.join("session.json"), "{}").unwrap();
        fs::write(session.join("session.sqlite"), "").unwrap();
        let photo = session.join("Capture").join("A.CR3");
        fs::write(&photo, b"raw bytes").unwrap();
        let metadata = serde_json::json!({ "version": 1, "rating": 0, "adjustments": recipe });
        fs::write(photo.with_file_name("A.CR3.rrdata"), metadata.to_string()).unwrap();
        let settings = AppSettings::default();
        let variant =
            crate::image_loader::decode_variant_for_frame(&recipe, &photo.to_string_lossy(), frame);
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(80, 60, |x, y| {
            image::Rgb([x as f32 / 80.0, y as f32 / 60.0, 0.25])
        }));
        write(&photo, &image, 40, &settings, variant, None).unwrap();
        write_full(&photo, &image, &settings, variant, None).unwrap();
        fs::rename(&photo, dir.join("elsewhere.CR3")).unwrap();
        assert!(!source_available(&photo));
        photo
    }

    /// An edit of frame 1 (ADR 0020: a new edit of a CR3 whose frame
    /// version 1 changes).
    pub(crate) fn frame_one_edit() -> serde_json::Value {
        serde_json::json!({"exposure": 1.0, "renderVersion": 4, "sourceFrameVersion": 1})
    }
}

/// Test helpers for other modules: a Standard proxy of a never-edited RAW,
/// and one made before `DISPLAY_COPY`.
#[cfg(test)]
pub(crate) fn write_for_test(source: &Path, image: &DynamicImage, size: u32) {
    let variant = DecodeVariant {
        multiscale: true,
        dead_test: DeadTest::IsolatedMedian,
        frame: 0,
        black: BlackLevels::UnbiasedWide,
        highlights: HighlightRebuild::Ratios,
        warp_planes: WarpPlanes::Output,
        raw_transmission: false,
    };
    write(source, image, size, &AppSettings::default(), variant, None).unwrap();
}

#[cfg(test)]
pub(crate) fn record_standard_frames_for_test(source: &Path, frames: Vec<u32>) {
    tests::edit_header(&proxy_path(source).unwrap(), |header| {
        header.facts.as_mut().unwrap().frames = Some(frames);
    });
}

/// Test hook: the Standard preview of `source` keeps the image key and
/// spread `measured` of its decode (None: a preview from before the spread,
/// with the key alone).
#[cfg(test)]
pub(crate) fn record_image_spread_for_test(source: &Path, measured: Option<[f32; 3]>) {
    tests::edit_header(&proxy_path(source).unwrap(), |header| {
        let facts = header.facts.as_mut().unwrap();
        facts.set_image_key(Some([0.1, 0.6, 0.3]));
        facts.image_spread = measured;
    });
}

#[cfg(test)]
pub(crate) fn clear_display_copy_marker_for_test(source: &Path) {
    let path = proxy_path(source).unwrap();
    let bytes = fs::read(&path).unwrap();
    let (mut header, at) = parse_header(&bytes).unwrap();
    header.display_copy = None;
    let json = serde_json::to_vec(&header).unwrap();
    let mut out = bytes[..8].to_vec();
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&bytes[at..]);
    fs::write(path, out).unwrap();
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// One photograph spelled with either separator has one set of
    /// previews (on Windows `Capture/A.RAF` and `Capture\A.RAF` are the
    /// same file; walking a folder spells it with `\`).
    #[test]
    fn previews_are_named_by_the_path_not_its_separator_spelling() {
        let joined = Path::new("Capture").join("A.RAF");
        assert_eq!(
            file_stem_for("Capture/A.RAF"),
            file_stem_for(&joined.to_string_lossy())
        );
        let root = std::env::temp_dir();
        assert_eq!(
            file_stem_for(&root.join("Shoot/A.RAF").to_string_lossy()),
            file_stem_for(&root.join("Shoot").join("A.RAF").to_string_lossy())
        );
    }

    /// What a never-edited RAW's decode is made for.
    const NEW_EDIT: DecodeVariant = DecodeVariant {
        multiscale: true,
        dead_test: DeadTest::IsolatedMedian,
        frame: 0,
        black: BlackLevels::UnbiasedWide,
        highlights: HighlightRebuild::Ratios,
        warp_planes: WarpPlanes::Output,
        raw_transmission: false,
    };
    /// A decode for an edit with the old colour noise filter.
    const LEGACY: DecodeVariant = DecodeVariant {
        multiscale: false,
        dead_test: DeadTest::SameColour,
        frame: 0,
        black: BlackLevels::Clipped,
        highlights: HighlightRebuild::Offsets,
        warp_planes: WarpPlanes::Output,
        raw_transmission: false,
    };

    fn key() -> ProxyKey {
        ProxyKey {
            file_size: 10,
            modified_ns: 20,
            decoder: "d".into(),
            engine: ENGINE_VERSION,
        }
    }

    #[test]
    fn proxies_round_trip_close_to_their_values() {
        // Ramps up to above white, steep in the shadows of the second
        // channel: within 4 % of the pixel's largest channel (the transfer
        // gives bright values less precision than the shadows; accuracy on
        // real photographs: crates/export/tests/proxy_codec_eval.rs).
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(301, 150, |x, y| {
            image::Rgb([
                0.01 + x as f32 / 300.0,
                0.01 + y as f32 / 37.0,
                2.5 - x as f32 / 120.0,
            ])
        }));
        let bytes = encode(&image, 3010, 1500, key());
        let proxy = decode(&bytes, &key()).expect("proxy");
        assert_eq!(proxy.image.dimensions(), (301, 150));
        assert_eq!((proxy.full_width, proxy.full_height), (3010, 1500));
        let (a, b) = (image.to_rgb32f(), proxy.image.to_rgb32f());
        for (p, q) in a.pixels().zip(b.pixels()) {
            let largest = p[0].max(p[1]).max(p[2]);
            for c in 0..3 {
                assert!(
                    (p[c] - q[c]).abs() <= largest * 0.04 + 1e-3,
                    "{p:?} vs {q:?}"
                );
            }
        }
        // Far below half floats (6 bytes per pixel).
        assert!(bytes.len() < 301 * 150 * 6 / 8, "{} bytes", bytes.len());
    }

    /// A proxy file as format 1 wrote it (half floats, no encoding field).
    fn format_1(image: &DynamicImage, key: ProxyKey, sample: Option<String>) -> Vec<u8> {
        let rgb = image.to_rgb32f();
        let (width, height) = rgb.dimensions();
        let mut header = serde_json::json!({
            "key": key, "fullWidth": width, "fullHeight": height,
            "width": width, "height": height, "rowsPerBand": F16_ROWS_PER_BAND,
        });
        if let Some(sample) = sample {
            header["sample"] = sample.into();
        }
        let header = serde_json::to_vec(&header).unwrap();
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(header.len() as u32).to_le_bytes());
        out.extend_from_slice(&header);
        for (i, band) in rgb
            .as_raw()
            .chunks((width * F16_ROWS_PER_BAND * 3) as usize)
            .enumerate()
        {
            let rows = F16_ROWS_PER_BAND.min(height - i as u32 * F16_ROWS_PER_BAND);
            let bytes = encode_f16_band(band, width as usize);
            out.extend_from_slice(&rows.to_le_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&bytes);
        }
        out
    }

    #[test]
    fn format_1_files_are_read_and_replaced_when_the_raw_is_decoded() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        let image = gradient(80, 60);
        let key = current_key(&photo, &settings, NEW_EDIT).unwrap();
        for kind in [ProxyKind::Standard, ProxyKind::Full] {
            let path = proxy_path_of(&photo, kind).unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, format_1(&image, key.clone(), None)).unwrap();
        }
        // Read at half-float precision (offline photographs open on them)...
        let read = read(&photo, &settings).unwrap().image.to_rgb32f();
        for (p, q) in image.to_rgb32f().as_raw().iter().zip(read.as_raw()) {
            assert!((p - q).abs() <= p.abs() * 1e-3 + 1e-4);
        }
        assert!(read_kind(&photo, ProxyKind::Full, &settings, None).is_some());
        // ...but not current: the next decode or build writes format 3.
        assert_eq!(stored_size(&photo, &settings), None);
        assert!(!has_full(&photo, &settings));
        write(&photo, &image, 80, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &image, &settings, NEW_EDIT, None).unwrap();
        assert_eq!(stored_size(&photo, &settings), Some(80));
        assert!(has_full(&photo, &settings));
        let path = proxy_path(&photo).unwrap();
        assert_eq!(fs::read(&path).unwrap()[4..8], FORMAT_VERSION.to_le_bytes());
        let header = read_header(&path).unwrap();
        assert_eq!(header.encoding, Encoding::Jxl);
        assert_eq!(header.transfer, Some(proxy_codec::TRANSFER));
        assert_eq!(
            header.source,
            Some(
                Path::new("Capture")
                    .join("A.ORF")
                    .to_string_lossy()
                    .into_owned()
            )
        );
    }

    /// A proxy file as format 2 wrote it (linear JPEG XL at distance 0.25,
    /// no transfer field).
    fn format_2(image: &DynamicImage, key: ProxyKey, source: &str) -> Vec<u8> {
        let rgb = image.to_rgb32f();
        let (width, height) = rgb.dimensions();
        let header = serde_json::to_vec(&serde_json::json!({
            "key": key, "fullWidth": width, "fullHeight": height,
            "width": width, "height": height, "rowsPerBand": JXL_ROWS_PER_BAND,
            "encoding": "jxl", "source": source,
        }))
        .unwrap();
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(header.len() as u32).to_le_bytes());
        out.extend_from_slice(&header);
        for (i, band) in rgb
            .as_raw()
            .chunks((width * JXL_ROWS_PER_BAND * 3) as usize)
            .enumerate()
        {
            let rows = JXL_ROWS_PER_BAND.min(height - i as u32 * JXL_ROWS_PER_BAND);
            let bytes = proxy_codec::encode(band, width as usize, 0.25, Transfer::Linear).unwrap();
            out.extend_from_slice(&rows.to_le_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&bytes);
        }
        out
    }

    #[test]
    fn format_2_files_are_read_and_replaced_when_the_raw_is_decoded() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        let image = gradient(300, 280);
        let key = current_key(&photo, &settings, NEW_EDIT).unwrap();
        for kind in [ProxyKind::Standard, ProxyKind::Full] {
            let path = proxy_path_of(&photo, kind).unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, format_2(&image, key.clone(), "Capture/A.ORF")).unwrap();
        }
        // Read as linear values (no transfer to invert)...
        let read = read(&photo, &settings).unwrap().image.to_rgb32f();
        assert_eq!(read.dimensions(), (300, 280));
        for (p, q) in image.to_rgb32f().pixels().zip(read.pixels()) {
            let largest = p[0].max(p[1]).max(p[2]);
            for c in 0..3 {
                assert!((p[c] - q[c]).abs() <= largest * 0.03 + 1e-3, "{p:?} {q:?}");
            }
        }
        assert!(read_kind(&photo, ProxyKind::Full, &settings, None).is_some());
        // ...but not current: replaced by format 3 at the next decode.
        assert_eq!(stored_size(&photo, &settings), None);
        assert!(!has_full(&photo, &settings));
        write(&photo, &image, 300, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &image, &settings, NEW_EDIT, None).unwrap();
        assert_eq!(stored_size(&photo, &settings), Some(300));
        assert!(has_full(&photo, &settings));
        // A format 2 file carried over by a relink keeps its version and
        // pixels; only its label changes.
        let other = photo.with_file_name("B.ORF");
        fs::write(&other, b"other raw").unwrap();
        let old = proxy_path(&photo).unwrap();
        fs::write(&old, format_2(&image, key.clone(), "Capture/A.ORF")).unwrap();
        let pixels = image_bytes(&old);
        fs::remove_file(proxy_path_of(&photo, ProxyKind::Full).unwrap()).unwrap();
        assert_eq!(carry_over(&photo, &other), 1);
        let moved = proxy_path(&other).unwrap();
        assert_eq!(fs::read(&moved).unwrap()[4..8], 2u32.to_le_bytes());
        assert_eq!(image_bytes(&moved), pixels);
        let header = read_header(&moved).unwrap();
        assert_eq!(
            header.source,
            Some(
                Path::new("Capture")
                    .join("B.ORF")
                    .to_string_lossy()
                    .into_owned()
            )
        );
        assert_eq!(header.transfer, None);
    }

    #[test]
    fn previews_of_the_square_root_transfer_are_read_and_replaced() {
        // Format 3 as #52 wrote it: `Half`, no knee, no file facts.
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        let image = gradient(300, 280);
        write(&photo, &image, 300, &settings, NEW_EDIT, None).unwrap();
        let path = proxy_path(&photo).unwrap();
        let bytes = fs::read(&path).unwrap();
        let (mut header, _) = parse_header(&bytes).unwrap();
        let half = Transfer::Half { k: 0.1 };
        header.transfer = Some(half);
        header.facts = None;
        let json = serde_json::to_vec(&header).unwrap();
        let mut out = bytes[..8].to_vec();
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(&json);
        let rgb = image.to_rgb32f();
        for (i, band) in rgb
            .as_raw()
            .chunks((300 * JXL_ROWS_PER_BAND * 3) as usize)
            .enumerate()
        {
            let rows = JXL_ROWS_PER_BAND.min(280 - i as u32 * JXL_ROWS_PER_BAND);
            let encoded = proxy_codec::encode(band, 300, 0.25, half).unwrap();
            out.extend_from_slice(&rows.to_le_bytes());
            out.extend_from_slice(&(encoded.len() as u32).to_le_bytes());
            out.extend_from_slice(&encoded);
        }
        fs::write(&path, out).unwrap();
        let read = read(&photo, &settings).unwrap().image.to_rgb32f();
        for (p, q) in rgb.pixels().zip(read.pixels()) {
            let largest = p[0].max(p[1]).max(p[2]);
            for c in 0..3 {
                assert!((p[c] - q[c]).abs() <= largest * 0.04 + 1e-3, "{p:?} {q:?}");
            }
        }
        assert_eq!(stored_size(&photo, &settings), None);
        write(&photo, &image, 300, &settings, NEW_EDIT, None).unwrap();
        let header = read_header(&path).unwrap();
        assert_eq!(header.transfer, Some(proxy_codec::TRANSFER));
        assert_eq!(stored_size(&photo, &settings), Some(300));
    }

    #[test]
    fn stale_or_damaged_proxies_are_ignored() {
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::new(70, 70));
        let bytes = encode(&image, 700, 700, key());
        let mut other = key();
        other.modified_ns = 21;
        assert!(decode(&bytes, &other).is_none());
        assert!(decode(&bytes[..bytes.len() - 3], &key()).is_none());
        assert!(decode(b"RTPX", &key()).is_none());
    }

    #[test]
    fn proxies_live_in_the_session_and_follow_it() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("Job");
        fs::create_dir_all(session.join("Capture")).unwrap();
        fs::write(session.join("session.json"), "{}").unwrap();
        fs::write(session.join("session.sqlite"), "").unwrap();
        let photo = session.join("Capture").join("A.ORF");
        let path = proxy_path(&photo).unwrap();
        assert!(path.starts_with(session.join(".cache").join("previews")));
        // The same relative path in a moved session gives the same name.
        let moved = dir.path().join("Moved").join("Capture").join("A.ORF");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        fs::write(dir.path().join("Moved").join("session.json"), "{}").unwrap();
        fs::write(dir.path().join("Moved").join("session.sqlite"), "").unwrap();
        assert_eq!(path.file_name(), proxy_path(&moved).unwrap().file_name());
        assert!(proxy_path(&dir.path().join("loose.ORF")).is_none());
        assert_eq!(proxy_size_for(1800), 2048);
        assert_eq!(proxy_size_for(2304), 2560);
        assert_eq!(proxy_size_for(9000), 3840);
    }

    /// A session with one fake RAW (`Capture/A.ORF`, bytes `content`).
    fn session_with_photo(dir: &Path, content: &[u8]) -> PathBuf {
        let session = dir.join("Job");
        fs::create_dir_all(session.join("Capture")).unwrap();
        fs::write(session.join("session.json"), "{}").unwrap();
        fs::write(session.join("session.sqlite"), "").unwrap();
        let photo = session.join("Capture").join("A.ORF");
        fs::write(&photo, content).unwrap();
        photo
    }

    /// Test hook: the Standard preview of `source` caches the camera crop
    /// `crop` (and no other facts).
    pub(crate) fn cache_camera_crop(source: &Path, crop: Vec<u32>) {
        cache_camera_crop_in_facts(source, crop, rawtonic_engine::source_facts::VERSION);
    }

    /// `cache_camera_crop` in facts of `version`.
    pub(crate) fn cache_camera_crop_in_facts(source: &Path, crop: Vec<u32>, version: u32) {
        let settings = AppSettings::default();
        write(source, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        rewrite_facts(source, ProxyKind::Standard, |facts| {
            facts.version = version;
            facts.camera_crop = Some(crop);
            facts.frames = Some(vec![0; rawtonic_engine::source_frame::VERSION as usize + 1]);
        });
    }

    #[test]
    fn cached_camera_reads_the_headers_only_and_picks_the_facts_that_record_the_crop() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        // An older 1:1 preview without the crop beside a rebuilt Standard one.
        rewrite_facts(&photo, ProxyKind::Full, |facts| {
            facts.version = 14;
            facts.camera_crop = None;
        });
        rewrite_facts(&photo, ProxyKind::Standard, |facts| {
            facts.camera_crop = Some(vec![0, 376, 4000, 2248]);
        });
        let (crops, _) = cached_camera(&photo);
        let crop = crops.expect("the Standard preview records the crop");
        assert!(
            crop.iter()
                .flatten()
                .any(|c| c.y == 376 && c.height == 2248)
        );
        // Nothing was registered for rendering.
        assert!(source_facts::registered(&photo.to_string_lossy()).is_none());
        // The file at that path changed since (another shot synced there):
        // its previews are not this file's.
        fs::write(&photo, b"another shot, another size").unwrap();
        assert!(cached_camera(&photo).0.is_none());
        // No preview: not known.
        let other = session_with_photo(&dir.path().join("x"), b"raw bytes");
        assert!(cached_camera(&other).0.is_none());
    }

    fn gradient(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(width, height, |x, y| {
            image::Rgb([x as f32 / width as f32, y as f32 / height as f32, 0.25])
        }))
    }

    #[test]
    fn standard_and_full_proxies_are_separate_files() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        let full = gradient(400, 300);
        write(&photo, &full, 200, &settings, NEW_EDIT, None).unwrap();
        assert_eq!(stored_size(&photo, &settings), Some(200));
        assert!(!has_full(&photo, &settings));
        write_full(&photo, &full, &settings, NEW_EDIT, None).unwrap();
        assert!(has_full(&photo, &settings));
        let standard = proxy_path_of(&photo, ProxyKind::Standard).unwrap();
        let one_to_one = proxy_path_of(&photo, ProxyKind::Full).unwrap();
        assert_ne!(standard, one_to_one);
        assert_eq!(standard.parent(), one_to_one.parent());
        let read_full = read_kind(&photo, ProxyKind::Full, &settings, None).unwrap();
        assert_eq!(read_full.image.dimensions(), (400, 300));
        assert_eq!((read_full.full_width, read_full.full_height), (400, 300));
        assert_eq!(
            read(&photo, &settings).unwrap().image.dimensions(),
            (200, 150)
        );
    }

    /// The multi view's background work holds a 1:1 preview's encode back
    /// band by band while a zoom runs: the hook runs before every band and
    /// the file is the one written without it.
    #[test]
    fn a_full_preview_waits_band_by_band_and_is_written_alike() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        let full = gradient(300, 2 * JXL_ROWS_PER_BAND + 10);
        write_full(&photo, &full, &settings, NEW_EDIT, None).unwrap();
        let path = proxy_path_of(&photo, ProxyKind::Full).unwrap();
        let plain = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let bands = std::sync::atomic::AtomicUsize::new(0);
        let before_band = || {
            bands.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        };
        write_full_with(&photo, &full, &settings, NEW_EDIT, None, &before_band).unwrap();
        assert_eq!(bands.into_inner(), 3);
        assert_eq!(fs::read(&path).unwrap(), plain);
    }

    /// A proxy stands only for a decode made for the colour noise filter of
    /// the photograph's stored recipe: the multi-scale filter's base has no
    /// decode-time chroma clean-up, the old filter's has.
    #[test]
    fn proxies_in_memory_serve_only_the_decode_variant_they_were_made_for() {
        // The key's variant fields read back as written.
        let settings = AppSettings::default();
        for multiscale in [false, true] {
            for dead_test in [
                DeadTest::SameColour,
                DeadTest::Adjacent,
                DeadTest::Isolated,
                DeadTest::IsolatedTexture,
                DeadTest::IsolatedBlack,
                DeadTest::IsolatedCross,
                DeadTest::IsolatedMedian,
            ] {
                for frame in [0, 1] {
                    for black in [
                        BlackLevels::Clipped,
                        BlackLevels::Unbiased,
                        BlackLevels::UnbiasedBorder,
                        BlackLevels::UnbiasedWide,
                    ] {
                        for highlights in [HighlightRebuild::Offsets, HighlightRebuild::Ratios] {
                            for warp_planes in [WarpPlanes::Output, WarpPlanes::Camera] {
                                for raw_transmission in [false, true] {
                                    let variant = DecodeVariant {
                                        multiscale,
                                        dead_test,
                                        frame,
                                        black,
                                        highlights,
                                        warp_planes,
                                        raw_transmission,
                                    };
                                    assert_eq!(
                                        variant_of_key(&decoder_key(&settings, variant)),
                                        variant
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        // Version 0's frame keeps the keys proxies were made with.
        for variant in [NEW_EDIT, LEGACY] {
            assert!(!decoder_key(&settings, variant).contains("frame"));
        }
        // A proxy kept for a photograph whose recipe was reset since (render
        // version 2 → 3) is not handed out for the new variant.
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let old = DecodeVariant {
            multiscale: true,
            dead_test: DeadTest::SameColour,
            frame: 0,
            black: BlackLevels::Clipped,
            highlights: HighlightRebuild::Offsets,
            warp_planes: WarpPlanes::Output,
            raw_transmission: false,
        };
        let proxy = write(&photo, &gradient(80, 60), 40, &settings, old, None).unwrap();
        let mut memory = ProxyMemory::default();
        memory.remember(&path, proxy);
        assert!(memory.get(&path, old).is_some());
        assert!(memory.get(&path, NEW_EDIT).is_none());
    }

    #[test]
    fn proxies_follow_the_colour_noise_filter_of_the_stored_recipe() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        let full = gradient(80, 60);
        // Never edited: a RAW develops with the multi-scale filter.
        write(&photo, &full, 40, &settings, LEGACY, None).unwrap();
        write_full(&photo, &full, &settings, LEGACY, None).unwrap();
        assert_eq!(stored_size(&photo, &settings), None);
        assert!(!has_full(&photo, &settings));
        write(&photo, &full, 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &full, &settings, NEW_EDIT, None).unwrap();
        assert_eq!(stored_size(&photo, &settings), Some(40));
        assert!(has_full(&photo, &settings));
        // An edit with the old filter makes them stale.
        let sidecar = crate::exif_processing::get_primary_sidecar_path(&photo);
        let recipe = serde_json::json!({
            "version": 1, "rating": 0,
            "adjustments": { "colorNoiseReduction": 25, "colorNoiseVersion": 1 },
        });
        fs::write(&sidecar, recipe.to_string()).unwrap();
        assert_eq!(stored_size(&photo, &settings), None);
        assert!(!has_full(&photo, &settings));
        write(&photo, &full, 40, &settings, LEGACY, None).unwrap();
        assert_eq!(stored_size(&photo, &settings), Some(40));
    }

    #[test]
    fn rows_of_a_full_proxy_decode_only_their_bands() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        // Three bands of 256 rows and a short fourth.
        let full = gradient(64, 900);
        write_full(&photo, &full, &settings, NEW_EDIT, None).unwrap();
        let whole = read_kind(&photo, ProxyKind::Full, &settings, None)
            .unwrap()
            .image
            .to_rgb32f();
        let rows = read_full_rows(&photo, &settings, (300, 520), (0, 64), None).unwrap();
        // The second and third bands only, bit-identical to the whole decode.
        assert_eq!((rows.width, rows.height, rows.row0), (64, 900, 256));
        assert_eq!((rows.col0, rows.cols), (0, 64));
        assert_eq!(rows.pixels.len(), 64 * 512 * 3);
        let stride = 64 * 3;
        assert_eq!(
            rows.pixels.as_slice(),
            &whole.as_raw()[256 * stride..768 * stride]
        );
        // Columns 10..30 of them.
        let part = read_full_rows(&photo, &settings, (300, 520), (10, 30), None).unwrap();
        assert_eq!((part.row0, part.col0, part.cols), (256, 10, 20));
        let expected: Vec<f32> = (256..768)
            .flat_map(|y| whole.as_raw()[y * stride + 30..y * stride + 90].to_vec())
            .collect();
        assert_eq!(part.pixels, expected);
        assert_eq!(full_size(&photo, &settings, None), Some((64, 900)));
        let last = read_full_rows(&photo, &settings, (899, 900), (0, 64), None).unwrap();
        assert_eq!((last.row0, last.pixels.len()), (768, 132 * stride));
        assert!(read_full_rows(&photo, &settings, (10, 901), (0, 64), None).is_none());
        assert!(read_full_rows(&photo, &settings, (10, 10), (0, 64), None).is_none());
        assert!(read_full_rows(&photo, &settings, (10, 20), (5, 65), None).is_none());
        // A Standard proxy has no full-resolution rows.
        write(&photo, &full, 300, &settings, NEW_EDIT, None).unwrap();
        discard_source(&photo, &[ProxyKind::Full]);
        assert!(read_full_rows(&photo, &settings, (0, 10), (0, 64), None).is_none());
        assert_eq!(full_size(&photo, &settings, None), None);
    }

    #[test]
    fn a_copy_with_a_new_date_keeps_its_proxies_but_new_content_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), &vec![7u8; 600 * 1024]);
        let settings = AppSettings::default();
        write(&photo, &gradient(64, 48), 64, &settings, NEW_EDIT, None).unwrap();
        // Copied without its dates (cp without -p): same bytes, newer time.
        let later = SystemTime::now() + Duration::from_secs(3600);
        fs::File::options()
            .append(true)
            .open(&photo)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(read(&photo, &settings).is_some());
        assert_eq!(stored_size(&photo, &settings), Some(64));
        // Rewritten with other content of the same size: stale.
        let mut other = vec![7u8; 600 * 1024];
        other[10] = 8;
        fs::write(&photo, &other).unwrap();
        assert!(read(&photo, &settings).is_none());
        assert!(stored_size(&photo, &settings).is_none());
    }

    /// A proxy file whose header lost its `facts` and `exif` (as previews
    /// made before they were kept).
    fn without_facts(path: &Path) {
        edit_header(path, |header| {
            header.facts = None;
            header.exif = None;
        });
    }

    /// Rewrites the header of the proxy file at `path` with `edit`.
    pub(super) fn edit_header(path: &Path, edit: impl FnOnce(&mut Header)) {
        let bytes = fs::read(path).unwrap();
        let (mut header, at) = parse_header(&bytes).unwrap();
        edit(&mut header);
        let json = serde_json::to_vec(&header).unwrap();
        let mut out = bytes[..8].to_vec();
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(&json);
        out.extend_from_slice(&bytes[at..]);
        fs::write(path, out).unwrap();
    }

    /// Rewrites the header of `path` (a proxy written by this module).
    fn rewrite_header(path: &Path, change: impl FnOnce(&mut Header)) {
        let bytes = fs::read(path).unwrap();
        let (mut header, at) = parse_header(&bytes).unwrap();
        change(&mut header);
        let json = serde_json::to_vec(&header).unwrap();
        let mut out = bytes[..8].to_vec();
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(&json);
        out.extend_from_slice(&bytes[at..]);
        fs::write(path, out).unwrap();
    }

    #[test]
    fn a_reduced_preview_that_clamped_colours_is_renewed_online_and_kept_offline() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        assert_eq!(stored_size(&photo, &settings), Some(40));
        assert!(!standard_display_copy_is_stale(&photo, &Value::Null));
        // Made before reductions kept colours beyond sRGB: no marker.
        let path = proxy_path(&photo).unwrap();
        rewrite_header(&path, |header| header.display_copy = None);
        assert!(standard_display_copy_is_stale(&photo, &Value::Null));
        // Online it is still shown, and made again by the next view or build.
        assert!(read(&photo, &settings).is_some());
        assert_eq!(stored_size(&photo, &settings), None);
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        assert_eq!(stored_size(&photo, &settings), Some(40));
        assert!(!standard_display_copy_is_stale(&photo, &Value::Null));
        // Offline (nothing to decode from) the old preview is all there is.
        rewrite_header(&path, |header| header.display_copy = None);
        fs::remove_file(&photo).unwrap();
        assert!(read(&photo, &settings).is_some());
        assert_eq!(stored_size(&photo, &settings), Some(40));
    }

    #[test]
    fn a_preview_of_the_whole_decode_was_never_reduced() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 80, &settings, NEW_EDIT, None).unwrap();
        rewrite_header(&proxy_path(&photo).unwrap(), |header| {
            header.display_copy = None
        });
        assert_eq!(stored_size(&photo, &settings), Some(80));
    }

    #[test]
    fn previews_with_facts_of_an_older_version_are_remade() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        assert!(stored_size(&photo, &settings).is_some());
        assert!(has_full(&photo, &settings));
        // Facts of an older version lack what newer readers use (version 3:
        // diffraction_sigma from the newer database; 4: lensfun defaults at
        // the body's crop factor with their whole lateral CA).
        for kind in [ProxyKind::Standard, ProxyKind::Full] {
            let path = proxy_path_of(&photo, kind).unwrap();
            let bytes = fs::read(&path).unwrap();
            let (mut header, at) = parse_header(&bytes).unwrap();
            header.facts.as_mut().unwrap().version = source_facts::VERSION - 1;
            let json = serde_json::to_vec(&header).unwrap();
            let mut out = bytes[..8].to_vec();
            out.extend_from_slice(&(json.len() as u32).to_le_bytes());
            out.extend_from_slice(&json);
            out.extend_from_slice(&bytes[at..]);
            fs::write(&path, out).unwrap();
        }
        assert_eq!(stored_size(&photo, &settings), None);
        assert!(!has_full(&photo, &settings));
    }

    /// Rewrites the facts in the header of `source`'s proxy of `kind`.
    fn rewrite_facts(source: &Path, kind: ProxyKind, change: impl FnOnce(&mut SourceFacts)) {
        let path = proxy_path_of(source, kind).unwrap();
        let bytes = fs::read(&path).unwrap();
        let (mut header, at) = parse_header(&bytes).unwrap();
        change(header.facts.as_mut().unwrap());
        let json = serde_json::to_vec(&header).unwrap();
        let mut out = bytes[..8].to_vec();
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(&json);
        out.extend_from_slice(&bytes[at..]);
        fs::write(&path, out).unwrap();
    }

    /// Develop asks for a never-edited RAW's lens default beside the load,
    /// possibly before anything registered its offline facts: the answer is
    /// still the default its export renders from those facts (review round
    /// 1 of the G71 Develop lens default), never "none".
    #[test]
    fn a_disconnected_never_edited_raw_gets_its_lens_default_before_it_opens() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        let params = crate::lens_correction::LensDistortionParams::polynomial(
            0.01,
            -0.02,
            0.0,
            [-0.3, 0.0, 0.0],
        );
        rewrite_facts(&photo, ProxyKind::Standard, |facts| {
            facts.camera_lens = None;
            facts.lensfun_default = Some(("Canon".into(), "Lens".into(), params.clone()));
        });
        let key = photo.to_string_lossy().into_owned();
        let away = dir.path().join("away.ORF");
        fs::rename(&photo, &away).unwrap();
        source_facts::forget(&key);
        let develop = crate::embedded_lens::lens_profile(&key, None, None, None, true).unwrap();
        let mut exported = serde_json::Value::Null;
        crate::embedded_lens::apply_default_checked(&mut exported, &photo, true).unwrap();
        assert_eq!(exported["lensCorrectionMode"], "auto");
        let lensfun = develop.settings.expect("the lensfun default");
        for key in [
            "lensCorrectionMode",
            "lensMaker",
            "lensModel",
            "lensDistortionParams",
        ] {
            assert_eq!(lensfun.get(key), exported.get(key), "{key}");
        }
        // The Lens tool's camera-data query is unchanged: none offline.
        assert!(crate::embedded_lens::lens_profile(&key, None, None, None, false).is_none());
        fs::rename(&away, &photo).unwrap();
        prepare_offline(&photo);
    }

    #[test]
    fn an_older_full_preview_does_not_drop_the_newer_base_look() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        // A rebuilt Standard preview knows the capture gain; the 1:1 one is
        // from before it (facts version 15).
        rewrite_facts(&photo, ProxyKind::Standard, |facts| {
            facts.base_look.as_mut().unwrap().capture_gain_ev = -1.0;
        });
        rewrite_facts(&photo, ProxyKind::Full, |facts| {
            facts.version = source_facts::VERSION - 1;
            facts.base_look.as_mut().unwrap().capture_gain_ev = 0.0;
        });
        let key = photo.to_string_lossy().into_owned();
        let away = dir.path().join("away.ORF");
        fs::rename(&photo, &away).unwrap();
        let gain = || {
            source_facts::registered(&key)
                .and_then(|facts| facts.base_look.clone())
                .map(|look| look.capture_gain_ev)
        };
        prepare_offline(&photo);
        assert_eq!(gain(), Some(-1.0));
        source_facts::forget(&key);
        read_kind(&photo, ProxyKind::Full, &settings, None);
        assert_eq!(gain(), Some(-1.0));
        fs::rename(&away, &photo).unwrap();
        prepare_offline(&photo);
    }

    #[test]
    fn an_older_full_preview_does_not_drop_the_newer_airlight() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        // A rebuilt Standard preview keeps the airlight; the 1:1 one is from
        // before it (facts version 21).
        rewrite_facts(&photo, ProxyKind::Standard, |facts| {
            facts.airlight = Some(0.31)
        });
        rewrite_facts(&photo, ProxyKind::Full, |facts| {
            facts.version = source_facts::VERSION - 1;
            facts.airlight = None;
        });
        let key = photo.to_string_lossy().into_owned();
        let away = dir.path().join("away.ORF");
        fs::rename(&photo, &away).unwrap();
        let airlight = || source_facts::registered(&key).and_then(|facts| facts.airlight);
        prepare_offline(&photo);
        assert_eq!(airlight(), Some(0.31));
        source_facts::forget(&key);
        read_kind(&photo, ProxyKind::Full, &settings, None);
        assert_eq!(airlight(), Some(0.31));
        fs::rename(&away, &photo).unwrap();
        prepare_offline(&photo);
    }

    #[test]
    fn an_older_full_preview_does_not_drop_the_newer_block_noise_level() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        // A rebuilt Standard preview keeps the block level; the 1:1 one is
        // from before it (facts version 23), of the same decode (the same
        // sample level).
        rewrite_facts(&photo, ProxyKind::Standard, |facts| {
            facts.noise_level = Some(0.01);
            facts.block_noise_level = Some(0.007)
        });
        rewrite_facts(&photo, ProxyKind::Full, |facts| {
            facts.version = source_facts::VERSION - 1;
            facts.noise_level = Some(0.01);
            facts.block_noise_level = None;
        });
        let key = photo.to_string_lossy().into_owned();
        let away = dir.path().join("away.ORF");
        fs::rename(&photo, &away).unwrap();
        let level = || source_facts::registered(&key).and_then(|facts| facts.block_noise_level);
        prepare_offline(&photo);
        assert_eq!(level(), Some(0.007));
        source_facts::forget(&key);
        read_kind(&photo, ProxyKind::Full, &settings, None);
        assert_eq!(level(), Some(0.007));
        // A Standard preview of another decode (another decoder preference:
        // another sample level) lends the 1:1 preview nothing.
        rewrite_facts(&photo, ProxyKind::Standard, |facts| {
            facts.noise_level = Some(0.012)
        });
        source_facts::forget(&key);
        read_kind(&photo, ProxyKind::Full, &settings, None);
        assert_eq!(level(), None);
        fs::rename(&away, &photo).unwrap();
        prepare_offline(&photo);
    }

    #[test]
    fn offline_photographs_render_with_the_file_facts_their_previews_keep() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        let key = photo.to_string_lossy().into_owned();
        let header = read_header(&proxy_path(&photo).unwrap()).unwrap();
        let facts = header.facts.clone().expect("facts kept with the preview");
        assert_eq!(facts.version, source_facts::VERSION);
        assert!(facts.base_look.is_some());
        // Online: nothing registered, the readers use the file.
        assert_eq!(prepare_offline(&photo), None);
        assert!(source_facts::registered(&key).is_none());
        read(&photo, &settings).unwrap();
        assert!(source_facts::registered(&key).is_none());
        // Offline: opening registers what the preview keeps.
        let away = dir.path().join("away.ORF");
        fs::rename(&photo, &away).unwrap();
        prepare_offline(&photo);
        assert_eq!(source_facts::registered(&key).as_deref(), Some(&facts));
        source_facts::forget(&key);
        read_kind(&photo, ProxyKind::Full, &settings, None).unwrap();
        assert_eq!(source_facts::registered(&key).as_deref(), Some(&facts));
        // Back online: the file again.
        fs::rename(&away, &photo).unwrap();
        prepare_offline(&photo);
        assert!(source_facts::registered(&key).is_none());

        // Previews made before facts were kept still open offline, without
        // them, and are not current (the next decode or build replaces them).
        for kind in [ProxyKind::Standard, ProxyKind::Full] {
            without_facts(&proxy_path_of(&photo, kind).unwrap());
        }
        assert_eq!(stored_size(&photo, &settings), None);
        assert!(!has_full(&photo, &settings));
        fs::rename(&photo, &away).unwrap();
        assert_eq!(prepare_offline(&photo), None);
        assert!(read(&photo, &settings).is_some());
        assert!(read_kind(&photo, ProxyKind::Full, &settings, None).is_some());
        assert!(source_facts::registered(&key).is_none());
    }

    #[test]
    fn proxies_with_the_old_inert_decoder_key_stay_usable_offline() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        for amount in ["2.5", "10.0"] {
            write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
            write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
            for kind in [ProxyKind::Standard, ProxyKind::Full] {
                edit_header(&proxy_path_of(&photo, kind).unwrap(), |header| {
                    header.key.decoder = format!("hl={amount};{}", header.key.decoder);
                });
            }
            assert!(read(&photo, &settings).is_some());
            assert!(has_full(&photo, &settings));
            let away = dir.path().join("elsewhere.ORF");
            fs::rename(&photo, &away).unwrap();
            assert!(read(&photo, &settings).is_some());
            assert!(has_full(&photo, &settings));
            fs::rename(&away, &photo).unwrap();
        }
    }

    #[test]
    fn previews_of_an_earlier_engine_open_offline_and_are_rebuilt_online() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        for kind in [ProxyKind::Standard, ProxyKind::Full] {
            edit_header(&proxy_path_of(&photo, kind).unwrap(), |header| {
                header.key.engine = ENGINE_VERSION - 1;
            });
        }
        // Online the earlier engine's previews are stale.
        assert!(read(&photo, &settings).is_none());
        assert!(!has_full(&photo, &settings));
        // Offline they are all there is.
        let away = dir.path().join("elsewhere.ORF");
        fs::rename(&photo, &away).unwrap();
        assert!(read(&photo, &settings).is_some());
        assert!(has_full(&photo, &settings));
        fs::rename(&away, &photo).unwrap();
        // A later engine's previews are not read offline either.
        for kind in [ProxyKind::Standard, ProxyKind::Full] {
            edit_header(&proxy_path_of(&photo, kind).unwrap(), |header| {
                header.key.engine = ENGINE_VERSION + 1;
            });
        }
        fs::rename(&photo, &away).unwrap();
        assert!(read(&photo, &settings).is_none());
        fs::rename(&away, &photo).unwrap();
    }

    #[test]
    fn an_offline_photograph_opens_on_its_proxies() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        assert!(source_available(&photo));
        // The volume went away (here: the file was moved out).
        fs::rename(&photo, dir.path().join("elsewhere.ORF")).unwrap();
        assert!(!source_available(&photo));
        assert_eq!(read(&photo, &settings).unwrap().full_width, 80);
        assert!(has_full(&photo, &settings));
        // Made with other decoder settings: not the photograph as it is shown.
        let other = AppSettings {
            raw_preprocessing_color_nr: Some(0.75),
            ..AppSettings::default()
        };
        assert!(read(&photo, &other).is_none());
        // Previews made for another decode variant (before the never-edited
        // default moved on, or before a recipe reset) still open offline:
        // no decode can replace them. (Only those: the master's own would be
        // kept beside them, PXR1.)
        fs::rename(dir.path().join("elsewhere.ORF"), &photo).unwrap();
        discard_source(&photo, &[ProxyKind::Standard, ProxyKind::Full]);
        let before_upgrade = DecodeVariant {
            multiscale: true,
            dead_test: DeadTest::SameColour,
            frame: 0,
            black: BlackLevels::Clipped,
            highlights: HighlightRebuild::Offsets,
            warp_planes: WarpPlanes::Output,
            raw_transmission: false,
        };
        write(
            &photo,
            &gradient(80, 60),
            40,
            &settings,
            before_upgrade,
            None,
        )
        .unwrap();
        write_full(&photo, &gradient(80, 60), &settings, before_upgrade, None).unwrap();
        assert!(read(&photo, &settings).is_none(), "online: decoded anew");
        fs::rename(&photo, dir.path().join("elsewhere.ORF")).unwrap();
        assert_eq!(read(&photo, &settings).unwrap().full_width, 80);
        assert!(has_full(&photo, &settings));
        assert!(read(&photo, &other).is_none());
        // The same with the file there but unreadable (its metadata known;
        // root reads it anyway, so the check only runs where it is not).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::rename(dir.path().join("elsewhere.ORF"), &photo).unwrap();
            fs::set_permissions(&photo, fs::Permissions::from_mode(0o000)).unwrap();
            if !source_available(&photo) {
                assert_eq!(read(&photo, &settings).unwrap().full_width, 80);
                assert!(has_full(&photo, &settings));
                assert!(read(&photo, &other).is_none());
            }
            fs::set_permissions(&photo, fs::Permissions::from_mode(0o644)).unwrap();
            fs::rename(&photo, dir.path().join("elsewhere.ORF")).unwrap();
        }
        // Nothing can be written for it.
        assert!(write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).is_err());
    }

    /// Offline, previews of any decode variant open, but never those of
    /// another frame of the RAW than the stored recipe's (ADR 0020): its
    /// coordinates belong to its own frame. A never-edited photograph takes
    /// the previews' frame. Every consumer reads through this check (the
    /// editor's proxy, multi view, thumbnails, the offline open).
    #[test]
    fn offline_previews_of_another_frame_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let first = session_with_photo(dir.path(), b"raw bytes");
        let photo = first.with_file_name("A.CR3");
        fs::rename(&first, &photo).unwrap();
        let settings = AppSettings::default();
        let old_frame = NEW_EDIT;
        let new_frame = DecodeVariant {
            frame: 1,
            ..NEW_EDIT
        };
        let sidecar = photo.with_file_name("A.CR3.rrdata");
        let save = |adjustments: serde_json::Value| {
            let metadata =
                serde_json::json!({ "version": 1, "rating": 0, "adjustments": adjustments });
            fs::write(&sidecar, metadata.to_string()).unwrap();
        };
        let away = dir.path().join("elsewhere.CR3");
        // The previews there are of `variant` only (a saved recipe's own
        // would otherwise be kept beside them, PXR1).
        let previews_of = |variant: DecodeVariant| {
            fs::rename(&away, &photo).ok();
            discard_source(&photo, &[ProxyKind::Standard, ProxyKind::Full]);
            write(&photo, &gradient(80, 60), 40, &settings, variant, None).unwrap();
            write_full(&photo, &gradient(80, 60), &settings, variant, None).unwrap();
            fs::rename(&photo, &away).unwrap();
            assert!(!source_available(&photo));
        };
        let readable = || {
            [
                read(&photo, &settings).is_some(),
                read_kind(&photo, ProxyKind::Full, &settings, None).is_some(),
                read_full_rows(&photo, &settings, (0, 4), (0, 4), None).is_some(),
                has_full(&photo, &settings),
                full_key(&photo, &settings, None).is_some(),
            ]
        };
        // An edit of frame 1 on previews of frame 0: none is read.
        save(serde_json::json!({"exposure": 1.0, "renderVersion": 4, "sourceFrameVersion": 1}));
        previews_of(old_frame);
        assert_eq!(readable(), [false; 5]);
        // Its own frame's previews are.
        previews_of(new_frame);
        assert_eq!(readable(), [true; 5]);
        // An edit of frame 0 on previews of frame 1: not read either.
        save(serde_json::json!({"exposure": 1.0, "renderVersion": 4}));
        assert_eq!(readable(), [false; 5]);
        // A never-edited photograph opens on either; a Reset's recipe of
        // frame 1 (its key only) on its own frame only.
        save(serde_json::json!({}));
        assert_eq!(readable(), [true; 5]);
        save(serde_json::json!({"sourceFrameVersion": 1}));
        assert_eq!(readable(), [true; 5]);
        previews_of(old_frame);
        assert_eq!(readable(), [false; 5]);
        save(serde_json::json!({}));
        assert_eq!(readable(), [true; 5]);
        // A new edit of a file whose newest frame is version 0's (an
        // unchanged CR3): its frame-0 previews open cold, nothing registered
        // yet, from the frames their own facts keep; not where those say
        // the file's frame changed.
        save(serde_json::json!({"exposure": 1.0, "renderVersion": 4, "sourceFrameVersion": 1}));
        for (frames, shown) in [(vec![0, 0], true), (vec![0, 1], false)] {
            for kind in [ProxyKind::Standard, ProxyKind::Full] {
                edit_header(&proxy_path_of(&photo, kind).unwrap(), |header| {
                    header.facts.as_mut().unwrap().frames = Some(frames.clone());
                });
            }
            source_facts::forget(&photo.to_string_lossy());
            assert_eq!(readable(), [shown; 5], "{frames:?}");
        }
    }

    /// PXV1: a proxy stands for the decode variant recorded in it. Previews
    /// made at render version 15 for a never-edited master: after the bump
    /// to 16 the master asks for another variant, and a virtual copy saved
    /// at 15 must still open offline from them (it was refused: the check
    /// compared with the master's current variant). The master itself keeps
    /// its old previews offline (shown as offline preview data, PVX2) and
    /// never gets them online, where a stale proxy is not read; a copy of
    /// a third variant is shown from neither kind.
    #[test]
    fn an_offline_copy_opens_on_the_previews_made_for_its_render_version() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let at = |version: u64| serde_json::json!({ "exposure": 0.5, "renderVersion": version });
        let variant_at =
            |version: u64| crate::image_loader::decode_variant_for_frame(&at(version), &path, 0);
        let (v15, master) = (
            variant_at(15),
            crate::image_loader::stored_decode_variant(&path),
        );
        assert_ne!(
            v15, master,
            "the bump changed the never-edited master's variant"
        );
        assert_eq!(master, NEW_EDIT);
        let settings = AppSettings::default();
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(80, 60, |x, y| {
            image::Rgb([x as f32 / 80.0, y as f32 / 60.0, 0.25])
        }));
        write(&photo, &image, 40, &settings, v15, None).unwrap();
        write_full(&photo, &image, &settings, v15, None).unwrap();
        let kinds = [ProxyKind::Standard, ProxyKind::Full];
        // Online: the stale previews are not read, and stand for the master
        // only (a copy at 15 decodes the RAW).
        assert!(read(&photo, &settings).is_none());
        for kind in kinds {
            assert_eq!(stands_for(&photo, &at(15), kind), Some(false));
            assert_eq!(
                stands_for(&photo, &serde_json::Value::Null, kind),
                Some(true)
            );
        }
        assert_eq!(stands_for_by_recipe(&photo, &at(15)), Some(false));
        assert!(!may_stand_for_variant(&photo, v15));
        fs::rename(&photo, dir.path().join("elsewhere.ORF")).unwrap();
        source_facts::forget(&path);
        // Offline: what `image_loader::open_offline` reads, and what it may
        // show it for.
        let standard = read(&photo, &settings).expect("the old Standard preview offline");
        let full =
            read_kind(&photo, ProxyKind::Full, &settings, None).expect("the old 1:1 preview");
        assert!(may_stand_for_variant(&photo, v15));
        for key in [&standard.key, &full.key] {
            assert_eq!(variant_of_key(&key.decoder), v15);
        }
        // The multi view and the thumbnails decide alike.
        for kind in kinds {
            assert_eq!(stands_for(&photo, &at(15), kind), Some(true));
            assert_eq!(
                stands_for(&photo, &serde_json::Value::Null, kind),
                Some(true)
            );
            assert_eq!(stands_for(&photo, &at(14), kind), Some(false));
            assert!(read_kind(&photo, kind, &settings, Some(&at(15))).is_some());
            assert!(read_kind(&photo, kind, &settings, Some(&at(14))).is_none());
        }
        assert_eq!(stands_for_by_recipe(&photo, &at(15)), Some(true));
        assert_eq!(stands_for_by_recipe(&photo, &at(14)), Some(false));
        // Only the 1:1 preview renewed (for the master) before going offline:
        // the copy at 15 still has its Standard one, not the 1:1.
        fs::rename(dir.path().join("elsewhere.ORF"), &photo).unwrap();
        write_full(&photo, &image, &settings, master, None).unwrap();
        fs::rename(&photo, dir.path().join("elsewhere.ORF")).unwrap();
        source_facts::forget(&path);
        assert_eq!(stands_for(&photo, &at(15), ProxyKind::Standard), Some(true));
        assert_eq!(stands_for(&photo, &at(15), ProxyKind::Full), Some(false));
        assert!(read_kind(&photo, ProxyKind::Full, &settings, Some(&at(15))).is_none());
        source_facts::forget(&path);
    }

    /// A virtual copy of `photo` (a six-digit editor id) saved with `recipe`.
    fn save_copy(photo: &Path, id: &str, recipe: &serde_json::Value) -> PathBuf {
        let sidecar =
            photo.with_file_name(rawtonic_metadata::photo_ref::sidecar_name(photo, Some(id)));
        let metadata = serde_json::json!({ "version": 1, "rating": 0, "adjustments": recipe });
        fs::write(&sidecar, metadata.to_string()).unwrap();
        sidecar
    }

    /// PXR1 (G11/G17, HOT4 review): after a decode-variant bump (render
    /// version 18 → 19), Build 1:1 Previews on the never-edited master
    /// writes previews of the master's new variant. A virtual copy saved at
    /// 18 asks for the older variant: its previews are kept beside the new
    /// ones, so it still opens offline at full resolution (they were
    /// replaced, and the copy could no longer be opened with the drive
    /// unplugged). Online nothing changes: the copy decodes the RAW.
    #[test]
    fn a_saved_copy_keeps_its_variants_previews_when_the_master_is_rebuilt() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let copy = serde_json::json!({ "exposure": 0.5, "renderVersion": 18 });
        let v18 = crate::image_loader::decode_variant_for_frame(&copy, &path, 0);
        let master = crate::image_loader::stored_decode_variant(&path);
        assert_eq!(
            (v18.dead_test, master.dead_test),
            (DeadTest::IsolatedCross, DeadTest::IsolatedMedian)
        );
        save_copy(&photo, "a1b2c3", &copy);
        let settings = AppSettings::default();
        let image = gradient(80, 60);
        // Made before the upgrade, when the never-edited master asked for
        // 18's variant; then Build 1:1 Previews after it.
        write(&photo, &image, 40, &settings, v18, None).unwrap();
        write_full(&photo, &image, &settings, v18, None).unwrap();
        write(&photo, &image, 40, &settings, master, None).unwrap();
        write_full(&photo, &image, &settings, master, None).unwrap();
        let kinds = [ProxyKind::Standard, ProxyKind::Full];
        // Online: the master reads its own, the copy none.
        for kind in kinds {
            let read = read_kind(&photo, kind, &settings, None).expect("the master's preview");
            assert_eq!(variant_of_key(&read.key.decoder), master);
            assert!(read_kind(&photo, kind, &settings, Some(&copy)).is_none());
        }
        fs::rename(&photo, dir.path().join("elsewhere.ORF")).unwrap();
        source_facts::forget(&path);
        for kind in kinds {
            let read = read_kind(&photo, kind, &settings, Some(&copy)).expect("the copy's preview");
            assert_eq!(variant_of_key(&read.key.decoder), v18, "{kind:?}");
            let read = read_kind(&photo, kind, &settings, None).expect("the master's preview");
            assert_eq!(variant_of_key(&read.key.decoder), master, "{kind:?}");
            assert_eq!(stands_for(&photo, &copy, kind), Some(true), "{kind:?}");
        }
        let rows = read_full_rows(&photo, &settings, (0, 4), (0, 4), Some(&copy)).unwrap();
        assert_eq!(variant_of_key(&rows.key.decoder), v18);
        assert_eq!(full_size(&photo, &settings, Some(&copy)), Some((80, 60)));
        let key = full_key(&photo, &settings, Some(&copy)).expect("the copy's 1:1 preview");
        assert_eq!(variant_of_key(&key.decoder), v18);
        assert_eq!(stands_for_by_recipe(&photo, &copy), Some(true));
        assert!(standard_header_is_current(&photo, &settings, &copy));
        source_facts::forget(&path);
    }

    /// PXR1: a kept preview stays only while a saved recipe asks for its
    /// decode variant; the cache counts, limits and clears it like the
    /// others, and removing or relinking the photograph takes it along.
    #[test]
    fn kept_previews_last_while_a_saved_recipe_asks_for_them() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let copy = serde_json::json!({ "exposure": 0.5, "renderVersion": 17 });
        let v17 = crate::image_loader::decode_variant_for_frame(&copy, &path, 0);
        let master = crate::image_loader::stored_decode_variant(&path);
        assert_ne!(v17, master);
        let settings = AppSettings::default();
        let image = gradient(80, 60);
        let previews = photo
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(".cache/previews");
        let build = |variant: DecodeVariant| {
            write(&photo, &image, 40, &settings, variant, None).unwrap();
            write_full(&photo, &image, &settings, variant, None).unwrap();
        };
        let counts = || {
            let usage = usage(&previews);
            (usage.standard_count, usage.full_count)
        };
        let both = [ProxyKind::Standard, ProxyKind::Full];
        // Nothing asks for 17's variant: replaced, as before.
        build(v17);
        build(master);
        assert_eq!(counts(), (1, 1));
        // A copy saved at 17: its previews are kept beside the master's and
        // count as previews (files and bytes).
        discard_source(&photo, &both);
        let sidecar = save_copy(&photo, "a1b2c3", &copy);
        build(v17);
        build(master);
        assert_eq!(counts(), (2, 2));
        let kept_full = kept_path_of(&photo, ProxyKind::Full, v17).unwrap();
        let own_full = proxy_path_of(&photo, ProxyKind::Full).unwrap();
        assert_eq!(
            usage(&previews).full_bytes,
            fs::metadata(&kept_full).unwrap().len() + fs::metadata(&own_full).unwrap().len()
        );
        // Rebuilding the master's keeps them.
        build(master);
        assert_eq!(counts(), (2, 2));
        // Discarding the 1:1 previews takes the kept one too; it is not
        // made again (no decode of 17's variant is stored).
        assert_eq!(discard(&previews, &[ProxyKind::Full], None), 2);
        build(master);
        assert_eq!(counts(), (2, 1));
        // The Standard previews' limit counts it, online like any other.
        assert_eq!(enforce_standard_limit(&previews, 1), 2);
        assert_eq!(counts(), (0, 1));
        // The copy deleted: the next build of the master's previews drops
        // the kept ones.
        discard_source(&photo, &both);
        build(v17);
        build(master);
        assert_eq!(counts(), (2, 2));
        fs::remove_file(&sidecar).unwrap();
        build(master);
        assert_eq!(counts(), (1, 1));
        assert!(!kept_full.exists());
        // Edited to 19 (the master's) it no longer asks for them either.
        discard_source(&photo, &both);
        save_copy(&photo, "a1b2c3", &copy);
        build(v17);
        build(master);
        assert_eq!(counts(), (2, 2));
        save_copy(
            &photo,
            "a1b2c3",
            &serde_json::json!({ "exposure": 0.5, "renderVersion": 19 }),
        );
        build(master);
        assert_eq!(counts(), (1, 1));
        // Removing the photograph's previews takes the kept ones.
        save_copy(&photo, "a1b2c3", &copy);
        discard_source(&photo, &both);
        build(v17);
        build(master);
        assert_eq!(discard_source(&photo, &both), 4);
        assert_eq!(counts(), (0, 0));
        // A relinked photograph keeps them: the copy opens offline there.
        build(v17);
        build(master);
        let moved = photo.with_file_name("B.ORF");
        assert_eq!(carry_over(&photo, &moved), 4);
        assert_eq!(counts(), (2, 2));
        assert!(!moved.exists());
        let read = read_kind(&moved, ProxyKind::Full, &settings, Some(&copy)).unwrap();
        assert_eq!(variant_of_key(&read.key.decoder), v17);
        // Export as Catalog with previews carries the kept Standard one.
        let exported = photo.with_file_name("C.ORF");
        assert!(copy_standard(&moved, &exported, None, None, &mut KeptIndex::default()).unwrap());
        assert!(
            kept_path_of(&exported, ProxyKind::Standard, v17)
                .unwrap()
                .is_file()
        );
        assert_eq!(counts(), (4, 2));
        source_facts::forget(&moved.to_string_lossy());
    }

    /// PXR1 review: kept previews are found by their names, not only through
    /// the photograph's own header: when its own preview went first (a 1:1
    /// expiry, the Standard limit), discarding its previews and Export as
    /// Catalog with previews still find them.
    #[test]
    fn kept_previews_are_found_without_the_photographs_own() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let copy = serde_json::json!({ "exposure": 0.5, "renderVersion": 17 });
        let v17 = crate::image_loader::decode_variant_for_frame(&copy, &path, 0);
        let master = crate::image_loader::stored_decode_variant(&path);
        save_copy(&photo, "a1b2c3", &copy);
        let settings = AppSettings::default();
        let image = gradient(80, 60);
        for variant in [v17, master] {
            write(&photo, &image, 40, &settings, variant, None).unwrap();
            write_full(&photo, &image, &settings, variant, None).unwrap();
        }
        for kind in [ProxyKind::Standard, ProxyKind::Full] {
            fs::remove_file(proxy_path_of(&photo, kind).unwrap()).unwrap();
        }
        let exported = photo.with_file_name("C.ORF");
        assert!(copy_standard(&photo, &exported, None, None, &mut KeptIndex::default()).unwrap());
        assert!(
            kept_path_of(&exported, ProxyKind::Standard, v17)
                .unwrap()
                .is_file()
        );
        assert_eq!(
            discard_sources(
                [photo.as_path(), exported.as_path()],
                &[ProxyKind::Full, ProxyKind::Standard]
            ),
            3
        );
        assert_eq!(
            usage(proxy_path(&photo).unwrap().parent().unwrap()),
            PreviewUsage::default()
        );
    }

    /// PXR1 review: offline, a kept preview made for exactly the recipe's
    /// decode variant wins over the photograph's own one of another variant
    /// that the master's frame would accept: a copy at 17, the master's own
    /// previews rebuilt at 18, then the master put back to a 17 edit (a
    /// snapshot): both open on 17's previews.
    #[test]
    fn offline_the_preview_made_for_the_recipes_variant_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let copy = serde_json::json!({ "exposure": 0.5, "renderVersion": 17 });
        let v17 = crate::image_loader::decode_variant_for_frame(&copy, &path, 0);
        let master = crate::image_loader::stored_decode_variant(&path);
        save_copy(&photo, "a1b2c3", &copy);
        let settings = AppSettings::default();
        let image = gradient(80, 60);
        for variant in [v17, master] {
            write(&photo, &image, 40, &settings, variant, None).unwrap();
            write_full(&photo, &image, &settings, variant, None).unwrap();
        }
        let snapshot = serde_json::json!({ "version": 1, "rating": 0, "adjustments": {"exposure": 1.0, "renderVersion": 17} });
        fs::write(photo.with_file_name("A.ORF.rrdata"), snapshot.to_string()).unwrap();
        fs::rename(&photo, dir.path().join("elsewhere.ORF")).unwrap();
        source_facts::forget(&path);
        for kind in [ProxyKind::Standard, ProxyKind::Full] {
            for recipe in [Some(&copy), None] {
                let read = read_kind(&photo, kind, &settings, recipe).unwrap();
                assert_eq!(
                    variant_of_key(&read.key.decoder),
                    v17,
                    "{kind:?} {recipe:?}"
                );
            }
        }
        let key = full_key(&photo, &settings, Some(&copy)).unwrap();
        assert_eq!(variant_of_key(&key.decoder), v17);
        source_facts::forget(&path);
    }

    /// PXR1 review round 2: offline, a preview of either size made for
    /// exactly the recipe's variant wins over one of another variant: a
    /// copy at 17 with only its Standard preview kept and the master's 1:1
    /// at 18, the master back on a 17 snapshot. The 1:1 preview stands for
    /// neither; both open on 17's Standard one. The master's recipe is not
    /// read for the copy when its sidecar is a cloud file not downloaded:
    /// the exact preview still opens, the other is not taken.
    #[test]
    fn offline_an_exact_standard_preview_wins_over_another_variants_full_one() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let copy = serde_json::json!({ "exposure": 0.5, "renderVersion": 17 });
        let v17 = crate::image_loader::decode_variant_for_frame(&copy, &path, 0);
        let master = crate::image_loader::stored_decode_variant(&path);
        save_copy(&photo, "a1b2c3", &copy);
        let settings = AppSettings::default();
        let image = gradient(80, 60);
        write(&photo, &image, 40, &settings, v17, None).unwrap();
        write(&photo, &image, 40, &settings, master, None).unwrap();
        write_full(&photo, &image, &settings, master, None).unwrap();
        let sidecar = photo.with_file_name("A.ORF.rrdata");
        let snapshot = serde_json::json!({ "version": 1, "rating": 0,
            "adjustments": {"exposure": 1.0, "renderVersion": 17} });
        fs::write(&sidecar, snapshot.to_string()).unwrap();
        fs::rename(&photo, dir.path().join("elsewhere.ORF")).unwrap();
        source_facts::forget(&path);
        for recipe in [Some(&copy), None] {
            assert!(read_kind(&photo, ProxyKind::Full, &settings, recipe).is_none());
            assert!(full_key(&photo, &settings, recipe).is_none());
            let read = read_kind(&photo, ProxyKind::Standard, &settings, recipe).unwrap();
            assert_eq!(variant_of_key(&read.key.decoder), v17, "{recipe:?}");
        }
        assert_eq!(stands_for(&photo, &copy, ProxyKind::Full), Some(false));
        crate::file_management::simulate_cloud_placeholder(&sidecar);
        let read = read_kind(&photo, ProxyKind::Standard, &settings, Some(&copy)).unwrap();
        assert_eq!(variant_of_key(&read.key.decoder), v17);
        assert_eq!(stands_for(&photo, &copy, ProxyKind::Standard), Some(true));
        assert_ne!(stands_for(&photo, &copy, ProxyKind::Full), Some(true));
        source_facts::forget(&path);
    }

    /// PXR1 review round 3: an exact preview of the other size that cannot
    /// open (made with other decoder settings) does not hide the fallback:
    /// a 1:1 preview at 17 with another colour noise setting, the Standard
    /// one rebuilt at 18 with the current settings, the master back on a
    /// 17 snapshot offline: it opens on the Standard one, as before.
    #[test]
    fn an_exact_preview_that_cannot_open_does_not_hide_the_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let v17 = crate::image_loader::decode_variant_for_frame(
            &serde_json::json!({ "renderVersion": 17 }),
            &path,
            0,
        );
        let master = crate::image_loader::stored_decode_variant(&path);
        let settings = AppSettings::default();
        let before = AppSettings {
            raw_preprocessing_color_nr: Some(0.75),
            ..AppSettings::default()
        };
        let image = gradient(80, 60);
        write_full(&photo, &image, &before, v17, None).unwrap();
        write(&photo, &image, 40, &settings, master, None).unwrap();
        let snapshot = serde_json::json!({ "version": 1, "rating": 0,
            "adjustments": {"exposure": 1.0, "renderVersion": 17} });
        fs::write(photo.with_file_name("A.ORF.rrdata"), snapshot.to_string()).unwrap();
        fs::rename(&photo, dir.path().join("elsewhere.ORF")).unwrap();
        source_facts::forget(&path);
        assert!(read_kind(&photo, ProxyKind::Full, &settings, None).is_none());
        let read = read_kind(&photo, ProxyKind::Standard, &settings, None).unwrap();
        assert_eq!(variant_of_key(&read.key.decoder), master);
        source_facts::forget(&path);
    }

    /// PXR1 review round 3: offline, the master's recipe a library keeps
    /// decides the fallback while its sidecar file is a cloud file not
    /// downloaded (the library's record needs no file): a rated, otherwise
    /// unedited photo opens on its preview from before the upgrade.
    #[test]
    fn offline_the_library_gives_the_masters_recipe_while_its_sidecar_is_evicted() {
        let dir = tempfile::tempdir().unwrap();
        let lib = rawtonic_catalog::Library::create(
            &dir.path().join("Job"),
            "Job",
            rawtonic_catalog::Mode::Session,
        )
        .unwrap();
        let photo = lib.directory.join("Capture").join("A.ORF");
        fs::create_dir_all(photo.parent().unwrap()).unwrap();
        fs::write(&photo, b"raw bytes").unwrap();
        let id = lib.add_asset(&photo).unwrap().id;
        let state = serde_json::json!({ "version": 1, "rating": 3, "adjustments": {} });
        lib.save_editor_state(&id, &state).unwrap();
        let path = photo.to_string_lossy().to_string();
        let v17 = crate::image_loader::decode_variant_for_frame(
            &serde_json::json!({ "renderVersion": 17 }),
            &path,
            0,
        );
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, v17, None).unwrap();
        let sidecar = photo.with_file_name("A.ORF.rrdata");
        fs::write(&sidecar, state.to_string()).unwrap();
        crate::file_management::simulate_cloud_placeholder(&sidecar);
        fs::rename(&photo, dir.path().join("elsewhere.ORF")).unwrap();
        source_facts::forget(&path);
        let recipe = serde_json::json!({});
        let read = read_kind(&photo, ProxyKind::Standard, &settings, Some(&recipe)).unwrap();
        assert_eq!(variant_of_key(&read.key.decoder), v17);
        source_facts::forget(&path);
    }

    /// PXR1 review round 3: with neither of its own previews left (the
    /// Standard limit took both Standard files, the 1:1 one expired), a
    /// rebuild of the Standard and then the 1:1 preview after the copy was
    /// deleted still drops the kept 1:1 one.
    #[test]
    fn a_rebuild_without_any_own_preview_drops_unused_kept_ones() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let copy = serde_json::json!({ "exposure": 0.5, "renderVersion": 17 });
        let v17 = crate::image_loader::decode_variant_for_frame(&copy, &path, 0);
        let master = crate::image_loader::stored_decode_variant(&path);
        let sidecar = save_copy(&photo, "a1b2c3", &copy);
        let settings = AppSettings::default();
        let image = gradient(80, 60);
        for variant in [v17, master] {
            write(&photo, &image, 40, &settings, variant, None).unwrap();
            write_full(&photo, &image, &settings, variant, None).unwrap();
        }
        let kept = kept_path_of(&photo, ProxyKind::Full, v17).unwrap();
        for path in [
            proxy_path_of(&photo, ProxyKind::Standard).unwrap(),
            kept_path_of(&photo, ProxyKind::Standard, v17).unwrap(),
            proxy_path_of(&photo, ProxyKind::Full).unwrap(),
        ] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_file(&sidecar).unwrap();
        write(&photo, &image, 40, &settings, master, None).unwrap();
        write_full(&photo, &image, &settings, master, None).unwrap();
        assert!(!kept.exists());
    }

    /// PXR1 review round 2: when the photograph's own 1:1 preview went first
    /// (expired) and the copy that asked for the kept one is deleted, the
    /// next 1:1 build still finds the kept one and drops it.
    #[test]
    fn a_rebuild_after_the_own_preview_went_drops_unused_kept_ones() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let copy = serde_json::json!({ "exposure": 0.5, "renderVersion": 17 });
        let v17 = crate::image_loader::decode_variant_for_frame(&copy, &path, 0);
        let master = crate::image_loader::stored_decode_variant(&path);
        let sidecar = save_copy(&photo, "a1b2c3", &copy);
        let settings = AppSettings::default();
        let image = gradient(80, 60);
        for variant in [v17, master] {
            write(&photo, &image, 40, &settings, variant, None).unwrap();
            write_full(&photo, &image, &settings, variant, None).unwrap();
        }
        let kept = kept_path_of(&photo, ProxyKind::Full, v17).unwrap();
        fs::remove_file(proxy_path_of(&photo, ProxyKind::Full).unwrap()).unwrap();
        fs::remove_file(&sidecar).unwrap();
        assert!(kept.is_file());
        write_full(&photo, &image, &settings, master, None).unwrap();
        assert!(!kept.exists());
    }

    /// PXR1 review: a virtual copy's sidecar that is a cloud file not
    /// downloaded is not read for what it asks (that would download it):
    /// the previews are kept as if it asked for them.
    #[test]
    fn an_evicted_copy_sidecar_keeps_the_previews_unread() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let path = photo.to_string_lossy().to_string();
        let old = serde_json::json!({ "exposure": 0.5, "renderVersion": 17 });
        let v17 = crate::image_loader::decode_variant_for_frame(&old, &path, 0);
        let master = crate::image_loader::stored_decode_variant(&path);
        // Its content (were it read) asks for 19's variant, not 17's.
        let sidecar = save_copy(
            &photo,
            "a1b2c3",
            &serde_json::json!({ "renderVersion": 19 }),
        );
        crate::file_management::simulate_cloud_placeholder(&sidecar);
        let settings = AppSettings::default();
        let image = gradient(80, 60);
        for variant in [v17, master, master] {
            write_full(&photo, &image, &settings, variant, None).unwrap();
        }
        assert!(
            kept_path_of(&photo, ProxyKind::Full, v17)
                .unwrap()
                .is_file()
        );
    }

    /// CRD5: online, a Standard preview of the file as it is now (same size
    /// and time) whose facts know every frame version gives the header check
    /// its frames, so the RAW is not read for them (here it cannot be: a read
    /// would answer the requested version itself). Facts that miss a version
    /// leave the file to decide.
    #[test]
    fn a_current_header_gives_its_frames_without_reading_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("Job");
        fs::create_dir_all(session.join("Capture")).unwrap();
        fs::write(session.join("session.json"), "{}").unwrap();
        fs::write(session.join("session.sqlite"), "").unwrap();
        let photo = session.join("Capture").join("A.CR3");
        fs::write(&photo, b"raw bytes").unwrap();
        let recipe = frame_fixture::frame_one_edit();
        let metadata = serde_json::json!({ "version": 1, "rating": 0, "adjustments": recipe });
        fs::write(photo.with_file_name("A.CR3.rrdata"), metadata.to_string()).unwrap();
        let settings = AppSettings::default();
        let variant =
            crate::image_loader::decode_variant_for_frame(&recipe, &photo.to_string_lossy(), 0);
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(80, 60, |x, y| {
            image::Rgb([x as f32 / 80.0, y as f32 / 60.0, 0.25])
        }));
        write(&photo, &image, 40, &settings, variant, None).unwrap();
        let every = source_frame::VERSION as usize + 1;
        let mut changed = vec![0; every];
        changed[1] = 1;
        for (frames, current) in [(vec![0; every], true), (changed, false), (vec![0], false)] {
            record_standard_frames_for_test(&photo, frames.clone());
            assert_eq!(
                standard_header_is_current(&photo, &settings, &recipe),
                current,
                "{frames:?}"
            );
        }
    }

    /// Offline and cold (nothing registered), a virtual copy of an edit from
    /// before the key stands for its master's previews of a new edit where
    /// the previews' facts say both frame versions develop the file alike.
    #[test]
    fn an_offline_copy_resolves_frames_from_the_previews() {
        use frame_fixture::{frame_one_edit, offline_cr3};
        let legacy = serde_json::json!({"exposure": 0.5, "renderVersion": 4});
        // A 1:1 preview from before frames were recorded beside a newer
        // Standard one: the Standard one's frames decide.
        for (frames, shared, full_frames) in [
            (vec![0, 0], true, true),
            (vec![0, 1], false, true),
            (vec![0, 0], true, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let photo = offline_cr3(dir.path(), frame_one_edit(), frames[1]);
            for kind in [ProxyKind::Standard, ProxyKind::Full] {
                edit_header(&proxy_path_of(&photo, kind).unwrap(), |header| {
                    header.facts.as_mut().unwrap().frames =
                        (kind == ProxyKind::Standard || full_frames).then(|| frames.clone());
                });
            }
            source_facts::forget(&photo.to_string_lossy());
            assert_eq!(
                stands_for(&photo, &legacy, ProxyKind::Standard),
                Some(shared),
                "{frames:?}"
            );
            assert_eq!(stands_for_by_recipe(&photo, &legacy), Some(shared));
            assert_eq!(
                stands_for(&photo, &frame_one_edit(), ProxyKind::Full),
                Some(true)
            );
            source_facts::forget(&photo.to_string_lossy());
        }
    }

    #[test]
    fn a_relinked_photograph_keeps_its_previews() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        let moved = photo.with_file_name("Renamed.ORF");
        fs::rename(&photo, &moved).unwrap();
        assert!(read(&moved, &settings).is_none());
        assert_eq!(carry_over(&photo, &moved), 2);
        assert_eq!(read(&moved, &settings).unwrap().full_width, 80);
        assert!(has_full(&moved, &settings));
        assert!(read(&photo, &settings).is_none());
        // Never over previews already there.
        let other = photo.with_file_name("Other.ORF");
        fs::write(&other, b"other raw").unwrap();
        write(&other, &gradient(8, 6), 4, &settings, NEW_EDIT, None).unwrap();
        assert_eq!(
            carry_over(&moved, &other),
            1,
            "only the 1:1 preview is free"
        );
        assert_eq!(read(&other, &settings).unwrap().full_width, 8);
        assert!(read(&moved, &settings).is_some(), "kept where it was");
    }

    /// EXHL4 review r1/r2: a preview from before the image spread still
    /// stands for every recipe (rejecting it sent Compare and the browser to
    /// a fast decode without any measures), and says that it does not keep
    /// the spread, so a tile developed from it keeps its key until a decode
    /// renews the preview (`standard_keeps_image_spread`, thumbnails.rs).
    #[test]
    fn a_preview_says_whether_it_keeps_the_image_spread() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        // A saved edit, so the recipes below ask for the master's decode.
        let metadata =
            serde_json::json!({ "version": 1, "rating": 0, "adjustments": {"contrast": 5} });
        fs::write(photo.with_file_name("A.ORF.rrdata"), metadata.to_string()).unwrap();
        let variant = crate::image_loader::stored_decode_variant(&photo.to_string_lossy());
        let measures = |image_spread| DecodeMeasures {
            noise_level: Some(0.01),
            block_noise_level: Some(0.008),
            image_key: Some([0.1, 0.6, 0.3]),
            airlight: Some(0.4),
            image_spread,
        };
        let pair = serde_json::json!({"exposure": 1.0, "highlights": -40});
        let on_layers = serde_json::json!({"exposure": 1.0,
            "masks": [{"adjustments": {"highlights": -20}}]});
        let single = [
            serde_json::json!({"exposure": 1.0}),
            serde_json::json!({"highlights": -40}),
            serde_json::json!({"exposure": -1.0, "highlights": -40}),
        ];
        let current = |recipe: &Value| standard_header_is_current(&photo, &settings, recipe);
        let keeps = |recipe: &Value| standard_keeps_image_spread(&photo, recipe);
        let image = gradient(80, 60);
        // No preview: nothing keeps it.
        assert!(!keeps(&pair));
        write(&photo, &image, 40, &settings, variant, Some(measures(None))).unwrap();
        assert!(single.iter().all(current) && current(&pair) && current(&on_layers));
        assert!(!keeps(&pair) && !keeps(&on_layers));
        let spread = Some([0.05, 0.5, 0.7]);
        write(
            &photo,
            &image,
            40,
            &settings,
            variant,
            Some(measures(spread)),
        )
        .unwrap();
        assert!(single.iter().all(current) && current(&pair) && current(&on_layers));
        assert!(keeps(&pair) && keeps(&on_layers));
        // And its measures reach the render with the spread.
        assert_eq!(
            read(&photo, &settings).unwrap().measures,
            Some(measures(spread))
        );
    }

    /// A preview keeps the measures of the decode it was made from, not the
    /// last full decode of the file (another recipe's decode may be newer).
    #[test]
    fn previews_keep_the_measures_of_their_own_decode() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        let path = photo.to_string_lossy().to_string();
        rawtonic_rawdecode::noise_level::record(&path, 0.03);
        rawtonic_rawdecode::image_key::record(&path, [0.2, 0.7, 0.4]);
        let own = DecodeMeasures {
            noise_level: Some(0.01),
            block_noise_level: Some(0.008),
            image_key: Some([0.1, 0.6, 0.3]),
            airlight: Some(0.4),
            image_spread: Some([0.05, 0.5, 0.7]),
        };
        write(
            &photo,
            &gradient(80, 60),
            40,
            &settings,
            NEW_EDIT,
            Some(own),
        )
        .unwrap();
        let facts = read_header(&proxy_path(&photo).unwrap())
            .unwrap()
            .facts
            .unwrap();
        assert_eq!(
            (facts.noise_level, facts.image_key, facts.image_key_median),
            (Some(0.01), Some([0.1, 0.6]), Some(0.3))
        );
        // And renders from it read them back (not the newer decode's).
        assert_eq!(read(&photo, &settings).unwrap().measures, Some(own));
        let mut memory = ProxyMemory::default();
        let kept = memory.remember(&path, read(&photo, &settings).unwrap());
        assert_eq!(kept.measures, Some(own));
    }

    /// The image part of a proxy file (everything after its header).
    fn image_bytes(path: &Path) -> Vec<u8> {
        let bytes = fs::read(path).unwrap();
        let (_, at) = parse_header(&bytes).unwrap();
        bytes[at..].to_vec()
    }

    #[test]
    fn carried_over_previews_name_their_new_photograph_and_can_be_evicted() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        let standard = proxy_path(&photo).unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(7200);
        mark_used_at(&standard, long_ago);
        let (pixels, full_pixels) = (
            image_bytes(&standard),
            image_bytes(&proxy_path_of(&photo, ProxyKind::Full).unwrap()),
        );
        let moved = photo.with_file_name("Renamed.ORF");
        fs::rename(&photo, &moved).unwrap();
        assert_eq!(carry_over(&photo, &moved), 2);
        for (kind, before) in [
            (ProxyKind::Standard, pixels),
            (ProxyKind::Full, full_pixels),
        ] {
            let path = proxy_path_of(&moved, kind).unwrap();
            let header = read_header(&path).unwrap();
            assert_eq!(
                header.source,
                Some(
                    Path::new("Capture")
                        .join("Renamed.ORF")
                        .to_string_lossy()
                        .into_owned()
                )
            );
            assert!(labels_file(header.source.as_deref().unwrap(), &path));
            // Same pixels, not re-encoded.
            assert_eq!(image_bytes(&path), before);
        }
        // The last use is kept (relinking is not a use).
        let new_standard = proxy_path(&moved).unwrap();
        let used = fs::metadata(&new_standard).unwrap().modified().unwrap();
        assert!(used < long_ago + Duration::from_secs(2), "{used:?}");
        assert!(has_full(&moved, &settings));
        // The relinked photograph is online: its Standard preview may go.
        let previews = new_standard.parent().unwrap().to_path_buf();
        assert_eq!(enforce_standard_limit(&previews, 1), 1);
        assert!(!new_standard.exists());
    }

    #[test]
    fn previews_whose_label_does_not_name_them_are_not_kept_as_offline() {
        // Carried over before carry_over relabelled: the header still names
        // the photograph's old path, which is gone.
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        let moved = photo.with_file_name("Renamed.ORF");
        fs::rename(&photo, &moved).unwrap();
        fs::rename(proxy_path(&photo).unwrap(), proxy_path(&moved).unwrap()).unwrap();
        let header = read_header(&proxy_path(&moved).unwrap()).unwrap();
        assert_eq!(
            header.source,
            Some(
                Path::new("Capture")
                    .join("A.ORF")
                    .to_string_lossy()
                    .into_owned()
            )
        );
        // A photograph really offline keeps its preview.
        let offline = moved.with_file_name("Offline.ORF");
        fs::write(&offline, b"offline raw").unwrap();
        write(&offline, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        fs::remove_file(&offline).unwrap();
        let previews = previews_dir_for_folder(moved.parent().unwrap()).unwrap();
        assert_eq!(enforce_standard_limit(&previews, 1), 1);
        assert!(!proxy_path(&moved).unwrap().exists());
        assert!(read(&offline, &settings).is_some());
    }

    #[test]
    fn usage_and_discarding_by_kind_and_last_use() {
        let dir = tempfile::tempdir().unwrap();
        let photo = session_with_photo(dir.path(), b"raw bytes");
        let settings = AppSettings::default();
        write(&photo, &gradient(80, 60), 40, &settings, NEW_EDIT, None).unwrap();
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        let previews = previews_dir_for_folder(photo.parent().unwrap()).unwrap();
        assert_eq!(
            Some(previews.clone()),
            proxy_path(&photo).map(|p| p.parent().unwrap().to_path_buf())
        );
        // The session folder itself maps to the same previews folder.
        assert_eq!(
            previews_dir_for_folder(&dir.path().join("Job")),
            Some(previews.clone())
        );
        let used = usage(&previews);
        assert_eq!((used.standard_count, used.full_count), (1, 1));
        assert!(used.standard_bytes > 0 && used.full_bytes > used.standard_bytes);
        // A 1:1 preview used recently stays; one unused for long goes.
        assert_eq!(
            discard(
                &previews,
                &[ProxyKind::Full],
                Some(Duration::from_secs(3600))
            ),
            0
        );
        let full = proxy_path_of(&photo, ProxyKind::Full).unwrap();
        fs::File::options()
            .append(true)
            .open(&full)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(7200))
            .unwrap();
        assert_eq!(
            discard(
                &previews,
                &[ProxyKind::Full],
                Some(Duration::from_secs(3600))
            ),
            1
        );
        assert!(!has_full(&photo, &settings));
        assert!(read(&photo, &settings).is_some());
        // Reading a 1:1 preview counts as a use.
        write_full(&photo, &gradient(80, 60), &settings, NEW_EDIT, None).unwrap();
        fs::File::options()
            .append(true)
            .open(&full)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(7200))
            .unwrap();
        read_kind(&photo, ProxyKind::Full, &settings, None).unwrap();
        assert_eq!(
            discard(
                &previews,
                &[ProxyKind::Full],
                Some(Duration::from_secs(3600))
            ),
            0
        );
        assert_eq!(
            discard_source(&photo, &[ProxyKind::Standard, ProxyKind::Full]),
            2
        );
        assert_eq!(usage(&previews), PreviewUsage::default());
    }

    #[test]
    fn the_standard_limit_discards_the_least_recently_used_online_previews() {
        let dir = tempfile::tempdir().unwrap();
        let session = session_with_photo(dir.path(), b"raw a")
            .parent()
            .unwrap()
            .to_path_buf();
        let settings = AppSettings::default();
        let photos: Vec<PathBuf> = ["A.ORF", "B.ORF", "C.ORF", "D.ORF"]
            .iter()
            .map(|name| {
                let photo = session.join(name);
                fs::write(&photo, name.as_bytes()).unwrap();
                write(&photo, &gradient(64, 48), 64, &settings, NEW_EDIT, None).unwrap();
                photo
            })
            .collect();
        let previews = previews_dir_for_folder(&session).unwrap();
        // Last used: A long ago (offline now), B, C, D most recently.
        for (i, photo) in photos.iter().enumerate() {
            fs::File::options()
                .append(true)
                .open(proxy_path(photo).unwrap())
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(3600 * (10 - i as u64)))
                .unwrap();
        }
        fs::rename(&photos[0], dir.path().join("away.ORF")).unwrap();
        let each = usage(&previews).standard_bytes / 4;
        // Within the limit: nothing goes.
        assert_eq!(enforce_standard_limit(&previews, each * 4), 0);
        // Room for about two: the offline A stays, B and C (oldest online) go.
        assert_eq!(enforce_standard_limit(&previews, each * 2 + each / 2), 2);
        assert!(read(&photos[0], &settings).is_some());
        assert!(stored_size(&photos[1], &settings).is_none());
        assert!(stored_size(&photos[2], &settings).is_none());
        assert_eq!(stored_size(&photos[3], &settings), Some(64));
        // Reading counts as a use.
        read(&photos[3], &settings).unwrap();
        let used = fs::metadata(proxy_path(&photos[3]).unwrap())
            .unwrap()
            .modified()
            .unwrap();
        assert!(SystemTime::now().duration_since(used).unwrap() < Duration::from_secs(60));
        assert_eq!(standard_limit(&settings), Some(10_000_000_000));
        let unlimited = AppSettings {
            standard_previews_limit_gb: Some(0),
            ..AppSettings::default()
        };
        assert_eq!(standard_limit(&unlimited), None);
    }

    #[test]
    fn photographs_outside_sessions_use_the_given_folder() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("cache").join("previews");
        let photo = dir.path().join("Pictures").join("B.ORF");
        let (folder, name) = location_with(&photo, Some(&outside)).unwrap();
        assert_eq!(folder, outside);
        let (_, other) =
            location_with(&dir.path().join("Other").join("B.ORF"), Some(&outside)).unwrap();
        assert_ne!(name, other);
        assert!(location_with(&photo, None).is_none());
    }
}
