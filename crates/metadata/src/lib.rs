//! Atomic sidecar IO. Original image files are never passed to this API.
pub mod culling;
mod error;
pub mod keywords;
pub mod labels;
pub mod photo_ref;
pub mod provenance;
pub mod resources;
pub mod sidecars;
mod xmp_input;
use anyhow::{Context, Result, ensure};
pub use error::MetadataError;
use serde::{Deserialize, Serialize};
pub use sidecars::{existing_sidecar, sidecar_path};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::Path,
};
use xmp_input::parse_packet;
pub use xmp_input::{check_xmp_input, read_xmp_bytes, read_xmp_text};

pub const XMP: &str = "http://ns.adobe.com/xap/1.0/";
/// Camera Raw settings (`crs:`), the develop settings Lightroom writes.
pub const CRS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
/// The key of a recipe's `adjustments` that holds the Lightroom HDR edit
/// settings (`crs:HDR…`/`crs:SDR…`, name → value) an import kept. Rawtonic
/// renders SDR only; the sidecar writer writes them back as `crs:` attributes.
pub const LIGHTROOM_HDR_KEY: &str = "lightroomHdr";

/// The ISO above 65,535 a file's EXIF states. PhotographicSensitivity has 16
/// bits (65,535 meaning "or more"), so such a value is in ISOSpeed,
/// RecommendedExposureIndex or StandardOutputSensitivity, the one
/// `sensitivity_type` names first. `None` when PhotographicSensitivity says a
/// lower value or no field says more.
pub fn iso_above_65535(
    sensitivity: Option<u32>,
    sensitivity_type: Option<u32>,
    standard_output_sensitivity: Option<u32>,
    recommended_exposure_index: Option<u32>,
    iso_speed: Option<u32>,
) -> Option<u32> {
    const LIMIT: u32 = 65_535;
    if sensitivity.is_some_and(|v| v > 0 && v < LIMIT) {
        return None;
    }
    let (standard, index, speed) = (
        standard_output_sensitivity,
        recommended_exposure_index,
        iso_speed,
    );
    let longer = match sensitivity_type {
        // The types whose first field is the standard output sensitivity.
        Some(1 | 4 | 5 | 7) => [standard, index, speed],
        Some(2) => [index, speed, standard],
        // Without a type, the order of the type an export derives from the
        // fields, so both show the same ISO.
        None => [standard, speed, index],
        _ => [speed, index, standard],
    };
    longer
        .into_iter()
        .chain([sensitivity])
        .flatten()
        .find(|&v| v > LIMIT)
}

/// Whether a `crs:` setting belongs to Lightroom's HDR edit (HDR mode, its
/// headroom and the SDR rendition's sliders).
pub fn is_lightroom_hdr_name(name: &str) -> bool {
    (name.starts_with("HDR") || name.starts_with("SDR"))
        && name.len() > 3
        && name.bytes().all(|b| b.is_ascii_alphanumeric())
}
pub const DC: &str = "http://purl.org/dc/elements/1.1/";
pub const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
pub const LR: &str = "http://ns.adobe.com/lightroom/1.0/";
/// Rawtonic's own properties (flag, recipe), written with the `rawtonic:` prefix.
pub const RT: &str = "https://rawtonic.cc/ns/1.0/";
/// The namespace written before the rename to Rawtonic (as Re-touch). Still
/// read, and replaced by `RT` whenever a sidecar is rewritten.
pub const FORMER_RT: &str = "https://retouch.photo/ns/1.0/";
pub const PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";
pub const IPTC_CORE: &str = "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/";
pub const XMP_RIGHTS: &str = "http://ns.adobe.com/xap/1.0/rights/";
pub const IPTC_EXT: &str = "http://iptc.org/std/Iptc4xmpExt/2008-02-29/";
/// XMP Dynamic Media: Lightroom Classic (15) and Bridge write the pick flag
/// as `xmpDM:pick` (1 pick, -1 reject, 0 none) with `xmpDM:good`.
pub const XMP_DM: &str = "http://ns.adobe.com/xmp/1.0/DynamicMedia/";
/// EXIF in XMP: `exif:DateTimeOriginal`, the capture time Lightroom's Edit
/// Capture Time and Rawtonic's Shift Capture Time write.
pub const EXIF: &str = "http://ns.adobe.com/exif/1.0/";
/// IPTC Digital Source Type of a photo with areas made by a generative model
/// (object removal, generative fill): the machine-readable marking the EU AI
/// Act (Art. 50(2)) asks of such output.
pub const DIGITAL_SOURCE_COMPOSITE_AI: &str =
    "http://cv.iptc.org/newscodes/digitalsourcetype/compositeWithTrainedAlgorithmicMedia";

/// How an IPTC field is stored in XMP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IptcKind {
    /// A simple property (attribute or element text).
    Simple,
    /// A language alternative (`rdf:Alt`), written as `x-default`.
    Alt,
    /// An unordered list, edited as one item per line.
    Bag,
    /// A field of `Iptc4xmpCore:CreatorContactInfo`.
    Contact,
}

/// The IPTC Core and Extension fields Rawtonic keeps (Capture One's and Lightroom's IPTC
/// panels): key in [`Metadata::iptc`], namespace, XMP name, kind. Title,
/// description, creator and copyright are Dublin Core fields of `Metadata`.
pub const IPTC_FIELDS: &[(&str, &str, &str, IptcKind)] = &[
    ("personInImage", IPTC_EXT, "PersonInImage", IptcKind::Bag),
    (
        "organisationInImageName",
        IPTC_EXT,
        "OrganisationInImageName",
        IptcKind::Bag,
    ),
    (
        "organisationInImageCode",
        IPTC_EXT,
        "OrganisationInImageCode",
        IptcKind::Bag,
    ),
    ("event", IPTC_EXT, "Event", IptcKind::Alt),
    ("modelAge", IPTC_EXT, "ModelAge", IptcKind::Bag),
    (
        "additionalModelInfo",
        IPTC_EXT,
        "AddlModelInfo",
        IptcKind::Simple,
    ),
    (
        "maxAvailHeight",
        IPTC_EXT,
        "MaxAvailHeight",
        IptcKind::Simple,
    ),
    ("maxAvailWidth", IPTC_EXT, "MaxAvailWidth", IptcKind::Simple),
    (
        "digitalSourceType",
        IPTC_EXT,
        "DigitalSourceType",
        IptcKind::Simple,
    ),
    ("subjectCode", IPTC_CORE, "SubjectCode", IptcKind::Bag),
    ("scene", IPTC_CORE, "Scene", IptcKind::Bag),
    (
        "intellectualGenre",
        IPTC_CORE,
        "IntellectualGenre",
        IptcKind::Simple,
    ),
    (
        "captionWriter",
        PHOTOSHOP,
        "CaptionWriter",
        IptcKind::Simple,
    ),
    ("dateCreated", PHOTOSHOP, "DateCreated", IptcKind::Simple),
    ("rightsUrl", XMP_RIGHTS, "WebStatement", IptcKind::Simple),
    ("headline", PHOTOSHOP, "Headline", IptcKind::Simple),
    ("location", IPTC_CORE, "Location", IptcKind::Simple),
    ("city", PHOTOSHOP, "City", IptcKind::Simple),
    ("state", PHOTOSHOP, "State", IptcKind::Simple),
    ("country", PHOTOSHOP, "Country", IptcKind::Simple),
    ("countryCode", IPTC_CORE, "CountryCode", IptcKind::Simple),
    (
        "jobId",
        PHOTOSHOP,
        "TransmissionReference",
        IptcKind::Simple,
    ),
    ("instructions", PHOTOSHOP, "Instructions", IptcKind::Simple),
    ("credit", PHOTOSHOP, "Credit", IptcKind::Simple),
    ("source", PHOTOSHOP, "Source", IptcKind::Simple),
    ("usageTerms", XMP_RIGHTS, "UsageTerms", IptcKind::Alt),
    (
        "creatorJobTitle",
        PHOTOSHOP,
        "AuthorsPosition",
        IptcKind::Simple,
    ),
    ("creatorEmail", IPTC_CORE, "CiEmailWork", IptcKind::Contact),
    ("creatorUrl", IPTC_CORE, "CiUrlWork", IptcKind::Contact),
    ("creatorPhone", IPTC_CORE, "CiTelWork", IptcKind::Contact),
    (
        "creatorAddress",
        IPTC_CORE,
        "CiAdrExtadr",
        IptcKind::Contact,
    ),
    ("creatorCity", IPTC_CORE, "CiAdrCity", IptcKind::Contact),
    ("creatorRegion", IPTC_CORE, "CiAdrRegion", IptcKind::Contact),
    (
        "creatorPostalCode",
        IPTC_CORE,
        "CiAdrPcode",
        IptcKind::Contact,
    ),
    ("creatorCountry", IPTC_CORE, "CiAdrCtry", IptcKind::Contact),
];

/// The XMP field of an IPTC key.
pub fn iptc_field(key: &str) -> Option<(&'static str, &'static str, IptcKind)> {
    IPTC_FIELDS
        .iter()
        .find(|(k, ..)| *k == key)
        .map(|(_, ns, name, kind)| (*ns, *name, *kind))
}

/// The IPTC key of a top-level XMP property (not contact fields).
fn iptc_key(namespace: Option<&str>, name: &str) -> Option<&'static str> {
    IPTC_FIELDS
        .iter()
        .find(|(_, ns, n, kind)| Some(*ns) == namespace && *n == name && *kind != IptcKind::Contact)
        .map(|(k, ..)| *k)
}

fn contact_key(namespace: Option<&str>, name: &str) -> Option<&'static str> {
    IPTC_FIELDS
        .iter()
        .find(|(_, ns, n, kind)| Some(*ns) == namespace && *n == name && *kind == IptcKind::Contact)
        .map(|(k, ..)| *k)
}

/// The most keywords one photograph holds (`Metadata::validate`).
pub const MAX_KEYWORDS: usize = 10_000;

/// Which of a photograph's creator and copyright the user cleared in the
/// library after it held a value (G42). A cleared field stays empty in
/// names and exports: the camera's Artist and Copyright (which import copied
/// into the library once) do not come back. A field never filled (a library
/// from before this record, a camera without it) takes the camera's value as
/// before. A record of the library, not part of what the photograph says:
/// stored beside the fields, never written to XMP, and never compared, so
/// two metadata with the same text are equal.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RightsCleared {
    #[serde(skip_serializing_if = "is_false")]
    pub creator: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub copyright: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl RightsCleared {
    pub fn is_none(&self) -> bool {
        !self.creator && !self.copyright
    }

    /// The record after `new` replaced `previous` as the user's write: a
    /// field that held text and is empty now is cleared, one with text is
    /// not, an empty one that was empty keeps what `previous` or `new`
    /// itself records (a caller that clears a field the library never held,
    /// as the EXIF field of a photo shows the camera's value, sets it).
    pub fn after(previous: &Metadata, new: &Metadata) -> Self {
        let step = |was: &str, is: &str, recorded: bool, requested: bool| {
            if !is.trim().is_empty() {
                false
            } else {
                recorded || requested || !was.trim().is_empty()
            }
        };
        Self {
            creator: step(
                &previous.creator,
                &new.creator,
                previous.rights_cleared.creator,
                new.rights_cleared.creator,
            ),
            copyright: step(
                &previous.copyright,
                &new.copyright,
                previous.rights_cleared.copyright,
                new.rights_cleared.copyright,
            ),
        }
    }

    /// Whether `other` records the same clears (`==` ignores them).
    pub fn same_as(&self, other: &Self) -> bool {
        self.creator == other.creator && self.copyright == other.copyright
    }
}

impl PartialEq for RightsCleared {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Metadata {
    pub rating: u8,
    pub label: String,
    pub flag: i8,
    pub keywords: Vec<String>,
    pub title: String,
    pub description: String,
    pub creator: String,
    pub copyright: String,
    /// Creator or copyright the user cleared (`RightsCleared`).
    #[serde(skip_serializing_if = "RightsCleared::is_none")]
    pub rights_cleared: RightsCleared,
    /// IPTC fields by [`IPTC_FIELDS`]. An absent key preserves the sidecar's
    /// value; an explicit empty string clears it on every write.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub iptc: BTreeMap<String, String>,
    /// What a sidecar write does with the corrected capture time. Never
    /// stored with the metadata: the library's correction is its own record
    /// and the catalog sets this for each write.
    #[serde(skip)]
    pub capture: CaptureWrite,
}

/// A date and time as XMP writes it (`2026-10-30T14:05:09.66+02:00`), at
/// least to the minute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmpDateTime {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// `HH:MM:SS` (seconds `00` when the value has minutes only).
    pub time: String,
    /// Fraction of the second as written, digits only.
    pub fraction: Option<String>,
    /// UTC offset as written: `±HH:MM`, or `Z` for UTC.
    pub offset: Option<String>,
}

impl XmpDateTime {
    /// Reads an XMP date with a time; None for anything else (a date
    /// alone, a malformed value).
    pub fn parse(text: &str) -> Option<Self> {
        let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
        let (date, rest) = text.trim().split_once('T')?;
        let mut parts = date.split('-');
        let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() || !digits(y, 4) || !digits(m, 2) || !digits(d, 2) {
            return None;
        }
        let (clock, offset) = match rest.find(['Z', '+', '-']) {
            Some(at) => (&rest[..at], Some(&rest[at..])),
            None => (rest, None),
        };
        let offset = match offset {
            None => None,
            Some("Z") => Some("Z".to_string()),
            Some(o) => {
                let (h, m) = o[1..].split_once(':')?;
                if !digits(h, 2) || !digits(m, 2) {
                    return None;
                }
                Some(o.to_string())
            }
        };
        let (clock, fraction) = match clock.split_once('.') {
            Some((clock, f)) if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => {
                (clock, Some(f.to_string()))
            }
            Some(_) => return None,
            None => (clock, None),
        };
        let fields: Vec<&str> = clock.split(':').collect();
        if !(2..=3).contains(&fields.len()) || !fields.iter().all(|f| digits(f, 2)) {
            return None;
        }
        if fraction.is_some() && fields.len() == 2 {
            return None;
        }
        Some(Self {
            date: date.to_string(),
            time: format!(
                "{}:{}:{}",
                fields[0],
                fields[1],
                fields.get(2).unwrap_or(&"00")
            ),
            fraction,
            offset,
        })
    }

    /// The XMP form: fraction and offset only when known.
    pub fn to_xmp(&self) -> String {
        let mut out = format!("{}T{}", self.date, self.time);
        if let Some(fraction) = &self.fraction {
            out.push('.');
            out.push_str(fraction);
        }
        if let Some(offset) = &self.offset {
            out.push_str(offset);
        }
        out
    }

    /// The UTC offset in `±HH:MM` form (`Z` is `+00:00`).
    pub fn utc_offset(&self) -> Option<&str> {
        self.offset
            .as_deref()
            .map(|o| if o == "Z" { "+00:00" } else { o })
    }

    /// The same wall time, to the fraction and the offset both state
    /// (trailing fraction zeros aside): a value that leaves one out says
    /// nothing against the other's, two that state different ones differ.
    pub fn same_moment(&self, other: &Self) -> bool {
        let fraction =
            |f: &Option<String>| f.as_deref().map(|f| f.trim_end_matches('0').to_string());
        let agree = |a: Option<String>, b: Option<String>| match (a, b) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        self.date == other.date
            && self.time == other.time
            && agree(fraction(&self.fraction), fraction(&other.fraction))
            && agree(
                self.utc_offset().map(str::to_string),
                other.utc_offset().map(str::to_string),
            )
    }
}

/// What a sidecar write does with `exif:DateTimeOriginal` and
/// `photoshop:DateCreated`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CaptureWrite {
    /// Leaves them as they are (a photograph without a correction).
    #[default]
    Keep,
    /// Writes both with the corrected capture time.
    Set(XmpDateTime),
    /// Removes those that still hold this time (what the library wrote or
    /// took from the sidecar as its correction): the correction was reset,
    /// so the camera's time applies again. Another value is left alone.
    Remove(XmpDateTime),
}

/// The capture time a sidecar states (`exif:DateTimeOriginal`), if it has
/// one with a time.
pub fn read_capture_time(text: &str) -> Result<Option<XmpDateTime>, MetadataError> {
    Ok(packet_capture_time(text)?)
}

fn packet_capture_time(text: &str) -> Result<Option<XmpDateTime>> {
    let doc = parse_packet(text)?;
    Ok(property(doc.root(), EXIF, "DateTimeOriginal")
        .as_deref()
        .and_then(XmpDateTime::parse))
}

impl Metadata {
    pub fn validate(&self) -> Result<(), MetadataError> {
        Ok(self.check()?)
    }

    fn check(&self) -> Result<()> {
        culling::Rating::try_from(self.rating)?;
        culling::Flag::try_from(self.flag)?;
        ensure!(self.keywords.len() <= MAX_KEYWORDS, "Too many keywords");
        for value in [
            &self.label,
            &self.title,
            &self.description,
            &self.creator,
            &self.copyright,
        ]
        .into_iter()
        .chain(self.keywords.iter())
        .chain(self.iptc.values())
        {
            ensure!(value.len() <= 1_000_000, "Metadata field too large");
            ensure!(
                !value
                    .chars()
                    .any(|c| c < '\u{20}' && !['\n', '\t', '\r'].contains(&c)),
                "Metadata contains invalid XML controls"
            );
        }
        for key in self.iptc.keys() {
            ensure!(iptc_field(key).is_some(), "Unknown IPTC field {key}");
        }
        Ok(())
    }

    /// Sets an IPTC field; an empty value removes it.
    pub fn set_iptc(&mut self, key: &str, value: &str) {
        let value = value.trim();
        if value.is_empty() {
            self.iptc.remove(key);
        } else {
            self.iptc.insert(key.to_string(), value.to_string());
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn managed(namespace: Option<&str>, name: &str) -> bool {
    match namespace {
        Some(XMP) => ["Rating", "Label"].contains(&name),
        Some(DC) => ["subject", "title", "description", "creator", "rights"].contains(&name),
        Some(LR) => name == "hierarchicalSubject",
        Some(RT | FORMER_RT) => ["Flag", "Recipe"].contains(&name),
        Some(XMP_DM) => ["pick", "good"].contains(&name),
        Some(PHOTOSHOP) => name == "LabelColor",
        _ => false,
    }
}

/// Whether a packet says anything about the culling flag: Rawtonic's own
/// `Flag` property, the shared `xmpDM:pick`, or a rejected rating
/// (`xmp:Rating` -1). Other editors
/// rewriting a sidecar may leave the flag out; reading such a packet back
/// keeps the library's flag rather than taking the absent one as "unflagged".
pub fn carries_flag(text: &str) -> Result<bool, MetadataError> {
    Ok(packet_carries_flag(text)?)
}

fn packet_carries_flag(text: &str) -> Result<bool> {
    let doc = parse_packet(text)?;
    let flag = |namespace: Option<&str>, name: &str| {
        (matches!(namespace, Some(RT | FORMER_RT)) && name == "Flag")
            || (namespace == Some(XMP_DM) && name == "pick")
    };
    let rejected = |namespace: Option<&str>, name: &str, value: &str| {
        namespace == Some(XMP) && name == "Rating" && value.trim() == "-1"
    };
    Ok(doc.descendants().filter(|n| n.is_element()).any(|node| {
        let tag = node.tag_name();
        flag(tag.namespace(), tag.name())
            || rejected(tag.namespace(), tag.name(), node.text().unwrap_or_default())
            || node.attributes().any(|attr| {
                flag(attr.namespace(), attr.name())
                    || rejected(attr.namespace(), attr.name(), attr.value())
            })
    }))
}

pub fn read_xmp(text: &str) -> Result<(Metadata, Option<serde_json::Value>), MetadataError> {
    Ok(parse_xmp(text)?)
}

fn parse_xmp(text: &str) -> Result<(Metadata, Option<serde_json::Value>)> {
    let doc = parse_packet(text)?;
    let mut result = Metadata::default();
    let mut recipe = None;
    // A rejected rating (another editor's reject) wins over a flag property
    // in any order: Rawtonic writes ratings 0–5 and its flag apart, so a -1
    // rating beside a pick is an outside change the flag did not follow.
    let mut rejected = false;
    // The pick flag other applications write (`xmpDM:pick`) wins over
    // Rawtonic's own property, which they leave as it was.
    let mut pick: Option<i8> = None;
    let mut flat = Vec::new();
    let mut hierarchical = Vec::new();
    let rdf = doc.descendants().find(|n| n.has_tag_name((RDF, "RDF")));
    for node in doc.descendants().filter(|n| {
        n.is_element()
            && (packet_property(*n, rdf)
                || (n.ancestors().any(|a| {
                    a.has_tag_name((IPTC_CORE, "CreatorContactInfo")) && packet_property(a, rdf)
                }) && (contact_key(n.tag_name().namespace(), n.tag_name().name()).is_some()
                    || n.has_tag_name((RDF, "Description"))))
                || (n.has_tag_name((RDF, "Description")) && rdf.is_some() && n.parent() == rdf))
    }) {
        let name = node.tag_name();
        for attr in node.attributes() {
            match (attr.namespace(), attr.name()) {
                (Some(XMP), "Rating") => {
                    let rating: i8 = attr.value().parse()?;
                    result.rating = rating.max(0) as u8;
                    rejected |= rating == -1;
                }
                (Some(XMP), "Label") => result.label = labels::stored(attr.value()),
                (Some(RT | FORMER_RT), "Flag") => result.flag = attr.value().parse()?,
                (Some(XMP_DM), "pick") => pick = Some(parse_pick(attr.value())?),
                (namespace, name) => {
                    let key = iptc_key(namespace, name).or_else(|| {
                        node.ancestors()
                            .any(|a| a.has_tag_name((IPTC_CORE, "CreatorContactInfo")))
                            .then(|| contact_key(namespace, name))
                            .flatten()
                            .or_else(|| {
                                node.has_tag_name((IPTC_CORE, "CreatorContactInfo"))
                                    .then(|| contact_key(namespace, name))
                                    .flatten()
                            })
                    });
                    if let Some(key) = key {
                        result.set_iptc(key, attr.value());
                    }
                }
            }
        }
        let value = || property_text(node);
        match (name.namespace(), name.name()) {
            (Some(XMP), "Rating") => {
                let rating: i8 = value().parse()?;
                result.rating = rating.max(0) as u8;
                rejected |= rating == -1;
            }
            (Some(XMP), "Label") => result.label = labels::stored(&value()),
            (Some(RT | FORMER_RT), "Flag") => result.flag = value().parse()?,
            (Some(XMP_DM), "pick") => pick = Some(parse_pick(&value())?),
            (Some(RT | FORMER_RT), "Recipe") => recipe = Some(serde_json::from_str(&value())?),
            (Some(DC), "title") => result.title = value(),
            (Some(DC), "description") => result.description = value(),
            // Several creators (Capture One adds the camera's artist to the
            // one set by hand) are one field, as Lightroom shows them.
            (Some(DC), "creator") => {
                let creators: Vec<&str> = node
                    .descendants()
                    .filter(|n| n.has_tag_name((RDF, "li")))
                    .filter_map(|n| n.text())
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .collect();
                result.creator = if creators.is_empty() {
                    value()
                } else {
                    creators.join("; ")
                };
            }
            (Some(DC), "rights") => result.copyright = value(),
            (namespace, tag)
                if iptc_key(namespace, tag).is_some()
                    || (contact_key(namespace, tag).is_some()
                        && node
                            .ancestors()
                            .any(|a| a.has_tag_name((IPTC_CORE, "CreatorContactInfo")))) =>
            {
                let key = iptc_key(namespace, tag).or_else(|| contact_key(namespace, tag));
                if let Some(key) = key {
                    let value = if iptc_field(key).is_some_and(|(_, _, kind)| kind == IptcKind::Bag)
                    {
                        node.descendants()
                            .filter(|n| n.has_tag_name((RDF, "li")))
                            .filter_map(|n| n.text())
                            .collect::<Vec<_>>()
                            .join("\n")
                    } else {
                        value()
                    };
                    result.set_iptc(key, &value);
                }
            }
            (Some(DC), "subject") | (Some(LR), "hierarchicalSubject") => {
                let list = if name.namespace() == Some(DC) {
                    &mut flat
                } else {
                    &mut hierarchical
                };
                list.extend(
                    node.descendants()
                        .filter(|n| n.has_tag_name((RDF, "li")))
                        .filter_map(|n| n.text())
                        .map(str::to_string),
                );
            }
            _ => {}
        }
    }
    result.keywords = keywords_from(flat, hierarchical);
    if let Some(pick) = pick {
        result.flag = pick;
    }
    if rejected {
        result.flag = -1;
    }
    result.validate()?;
    Ok((result, recipe))
}

fn parse_pick(value: &str) -> Result<i8> {
    let pick: i8 = value.trim().parse()?;
    Ok(pick.clamp(-1, 1))
}

/// A photo's keywords from the flat `dc:subject` and the hierarchical
/// `lr:hierarchicalSubject` (`A|B|C`). With a hierarchy, its entries are the
/// keywords, each as assigned (also a root keyword named like a level of a
/// path, or a path's ancestor that Capture One lists); `dc:subject`, where
/// Lightroom and Capture One list every level of the paths as a term, only
/// adds the terms no entry holds (written by an application that writes
/// `dc:subject` only).
fn keywords_from(flat: Vec<String>, hierarchical: Vec<String>) -> Vec<String> {
    let clean = |list: Vec<String>| {
        let mut seen = HashSet::new();
        list.into_iter()
            .map(|k| keywords::normalize(&k))
            .filter(|k| !k.is_empty() && seen.insert(k.clone()))
            .collect::<Vec<_>>()
    };
    let flat = clean(flat);
    let mut hierarchical = clean(hierarchical);
    let mut assigned: HashSet<&str> = hierarchical.iter().map(String::as_str).collect();
    assigned.extend(
        hierarchical
            .iter()
            .filter(|k| k.contains('|'))
            .flat_map(|k| k.split('|').map(str::trim)),
    );
    let flat_only: Vec<_> = flat
        .into_iter()
        .filter(|term| !assigned.contains(term.as_str()))
        .collect();
    hierarchical.extend(flat_only);
    hierarchical
}

/// The terms of `dc:subject` for the keywords: every level of a
/// hierarchical keyword as a term of its own, as Lightroom writes them.
fn subject_terms(keywords: &[String]) -> Vec<&str> {
    let mut seen = HashSet::new();
    keywords
        .iter()
        .flat_map(|k| k.split('|'))
        .map(str::trim)
        .filter(|term| !term.is_empty() && seen.insert(*term))
        .collect()
}

/// Namespace declarations for [`iptc_elements`]; none without IPTC, so
/// sidecars and exports without IPTC stay as they were.
fn iptc_namespaces(metadata: &Metadata) -> String {
    if metadata.iptc.is_empty() {
        return String::new();
    }
    let mut namespaces = format!(
        " xmlns:photoshop=\"{PHOTOSHOP}\" xmlns:Iptc4xmpCore=\"{IPTC_CORE}\" xmlns:xmpRights=\"{XMP_RIGHTS}\""
    );
    if metadata.iptc.iter().any(|(key, value)| {
        !value.trim().is_empty() && iptc_field(key).is_some_and(|(ns, _, _)| ns == IPTC_EXT)
    }) {
        namespaces.push_str(&format!(" xmlns:Iptc4xmpExt=\"{IPTC_EXT}\""));
    }
    namespaces
}

/// The first value of a simple property (attribute or element text, or the
/// first `rdf:li`) anywhere in the packet.
fn property_text(node: roxmltree::Node) -> String {
    let default = node.descendants().find(|n| {
        n.has_tag_name((RDF, "li"))
            && n.attribute(("http://www.w3.org/XML/1998/namespace", "lang")) == Some("x-default")
    });
    default
        .or_else(|| node.descendants().find(|n| n.has_tag_name((RDF, "li"))))
        .map(|n| n.text().unwrap_or_default())
        .or_else(|| node.text())
        .unwrap_or_default()
        .to_string()
}

fn property(root: roxmltree::Node, namespace: &str, name: &str) -> Option<String> {
    root.descendants()
        .filter(|n| n.is_element())
        .find_map(|node| {
            if let Some(value) = node.attribute((namespace, name)) {
                return Some(value.to_string());
            }
            node.has_tag_name((namespace, name))
                .then(|| property_text(node))
        })
}

/// What other applications keep inside the sidecar's creator contact
/// structure (properties Rawtonic does not model), for the structure
/// Rawtonic writes in its place: the start tag's namespace declarations and
/// attributes, and the child elements, copied as they are. The declarations
/// are those in scope at the old structure, so the copies mean the same.
#[derive(Default)]
struct ForeignContact {
    start: String,
    children: String,
}

/// Prefixes the description Rawtonic writes declares (`merge_xmp`).
const OWN_PREFIXES: [(&str, &str); 9] = [
    ("xmpDM", XMP_DM),
    ("rdf", RDF),
    ("xmp", XMP),
    ("dc", DC),
    ("lr", LR),
    ("rawtonic", RT),
    ("photoshop", PHOTOSHOP),
    ("Iptc4xmpCore", IPTC_CORE),
    ("xmpRights", XMP_RIGHTS),
];

fn foreign_contact(text: &str, root: roxmltree::Node) -> Result<ForeignContact> {
    let Some(node) = root
        .descendants()
        .find(|n| n.has_tag_name((IPTC_CORE, "CreatorContactInfo")))
    else {
        return Ok(ForeignContact::default());
    };
    // The structure as `rdf:parseType="Resource"` or a nested description.
    let inner = node
        .children()
        .find(|n| n.has_tag_name((RDF, "Description")));
    let mut start = String::new();
    let mut children = String::new();
    for holder in std::iter::once(node).chain(inner) {
        for attr in holder.attributes() {
            if attr.namespace() != Some(RDF) && contact_key(attr.namespace(), attr.name()).is_none()
            {
                start.push(' ');
                start.push_str(&text[attr.range()]);
            }
        }
    }
    for child in inner.unwrap_or(node).children().filter(|n| n.is_element()) {
        let tag = child.tag_name();
        if contact_key(tag.namespace(), tag.name()).is_none() {
            children.push_str(&text[child.range()]);
        }
    }
    if start.is_empty() && children.is_empty() {
        return Ok(ForeignContact::default());
    }
    // Copies keep their meaning under the declarations in scope where the
    // children are (the nested description's, when there is one); an outer
    // attribute whose prefix the nested description redeclares would not.
    let scope = inner.unwrap_or(node);
    if let Some(inner) = inner {
        for attr in node.attributes() {
            let Some(prefix) = text[attr.range_qname()].split_once(':').map(|(p, _)| p) else {
                continue;
            };
            ensure!(
                inner.lookup_namespace_uri(Some(prefix)) == attr.namespace(),
                "XMP prefix {prefix} is redeclared in the creator contact; refusing to rewrite it"
            );
        }
    }
    let mut declarations = String::new();
    for ns in scope.namespaces() {
        match ns.name() {
            Some("xml") => {}
            Some(prefix) => match OWN_PREFIXES.iter().find(|(own, _)| *own == prefix) {
                Some((_, uri)) => ensure!(
                    *uri == ns.uri(),
                    "XMP prefix {prefix} names another namespace; refusing to rewrite the creator contact"
                ),
                None => declarations.push_str(&format!(" xmlns:{prefix}=\"{}\"", escape(ns.uri()))),
            },
            None => declarations.push_str(&format!(" xmlns=\"{}\"", escape(ns.uri()))),
        }
    }
    Ok(ForeignContact {
        start: declarations + &start,
        children,
    })
}

/// The IPTC fields as XMP elements (prefixes declared by the caller).
fn iptc_elements(
    metadata: &Metadata,
    kept_contact: &BTreeMap<String, String>,
    foreign: &ForeignContact,
) -> String {
    let prefix = |ns: &str| match ns {
        PHOTOSHOP => "photoshop",
        IPTC_CORE => "Iptc4xmpCore",
        IPTC_EXT => "Iptc4xmpExt",
        _ => "xmpRights",
    };
    let mut out = String::new();
    let mut contact = String::new();
    for (key, ns, name, kind) in IPTC_FIELDS {
        let value = metadata.iptc.get(*key).or_else(|| {
            (*kind == IptcKind::Contact)
                .then(|| kept_contact.get(*key))
                .flatten()
        });
        let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
            continue;
        };
        let tag = format!("{}:{name}", prefix(ns));
        match kind {
            IptcKind::Bag => {
                out.push_str(&format!("<{tag}><rdf:Bag>"));
                for item in value.lines().map(str::trim).filter(|v| !v.is_empty()) {
                    out.push_str(&format!("<rdf:li>{}</rdf:li>", escape(item)));
                }
                out.push_str(&format!("</rdf:Bag></{tag}>"));
            }
            IptcKind::Simple => out.push_str(&format!("<{tag}>{}</{tag}>", escape(value))),
            IptcKind::Alt => out.push_str(&format!(
                "<{tag}><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></{tag}>",
                escape(value)
            )),
            IptcKind::Contact => contact.push_str(&format!("<{tag}>{}</{tag}>", escape(value))),
        }
    }
    if !contact.is_empty() || !foreign.start.is_empty() || !foreign.children.is_empty() {
        out.push_str(&format!(
            "<Iptc4xmpCore:CreatorContactInfo{} rdf:parseType=\"Resource\">{contact}{}</Iptc4xmpCore:CreatorContactInfo>",
            foreign.start, foreign.children
        ));
    }
    out
}

/// Update only the namespaces/properties owned by this model; Adobe develop,
/// maker namespaces and unmodeled IPTC remain byte-for-byte untouched. An
/// empty file holds nothing to keep: a new packet is made.
pub fn merge_xmp(
    existing: Option<&str>,
    metadata: &Metadata,
    recipe: Option<&serde_json::Value>,
) -> Result<String, MetadataError> {
    let existing = existing.filter(|packet| !packet.is_empty());
    Ok(merge_packet(existing, metadata, recipe)?)
}

// Tokenize the start tag: quoted attribute values may contain literal `>`.
fn opening_tag(raw: &str) -> Result<(usize, String, bool)> {
    let mut reader = quick_xml::Reader::from_str(raw);
    let event = reader.read_event()?;
    let (tag, empty) = match event {
        quick_xml::events::Event::Start(tag) => (tag, false),
        quick_xml::events::Event::Empty(tag) => (tag, true),
        _ => anyhow::bail!("Expected an XML opening tag"),
    };
    Ok((
        reader.buffer_position() as usize - 1,
        std::str::from_utf8(tag.name().as_ref())?.to_string(),
        empty,
    ))
}

fn packet_property<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    rdf: Option<roxmltree::Node<'a, 'input>>,
) -> bool {
    node.parent().is_some_and(|parent| {
        parent.has_tag_name((RDF, "Description")) && rdf.is_some() && parent.parent() == rdf
    })
}

fn retained_language_array(node: roxmltree::Node) -> bool {
    node.children()
        .find(|n| n.has_tag_name((RDF, "Alt")))
        .is_some_and(|alt| {
            alt.children()
                .filter(|n| n.has_tag_name((RDF, "li")))
                .any(|n| {
                    n.attribute(("http://www.w3.org/XML/1998/namespace", "lang"))
                        != Some("x-default")
                })
        })
}

type LanguageAlternatives = BTreeMap<String, HashSet<String>>;

// Edit language arrays in their original namespace context. Unrelated items,
// qualifiers, whitespace and entity spellings remain byte-for-byte untouched.
fn edit_language_alternatives(
    base: &str,
    metadata: &Metadata,
) -> Result<(String, LanguageAlternatives)> {
    let doc = parse_packet(base)?;
    let rdf = doc.descendants().find(|n| n.has_tag_name((RDF, "RDF")));
    let mut edits = Vec::new();
    let mut kept = LanguageAlternatives::new();
    let mut patched_size = base.len();
    let mut edit = |range: std::ops::Range<usize>, replacement: String| {
        patched_size = patched_size - range.len() + replacement.len();
        xmp_input::check_packet_size(patched_size)?;
        edits.push((range, replacement));
        Ok::<_, anyhow::Error>(())
    };
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && packet_property(*n, rdf))
    {
        let ns = node.tag_name().namespace().unwrap_or_default();
        let name = node.tag_name().name();
        let value = match (ns, name) {
            (DC, "title") => Some(&metadata.title),
            (DC, "description") => Some(&metadata.description),
            (DC, "rights") => Some(&metadata.copyright),
            _ => IPTC_FIELDS
                .iter()
                .find_map(|(key, namespace, field, kind)| {
                    (*namespace == ns && *field == name && *kind == IptcKind::Alt)
                        .then(|| metadata.iptc.get(*key))
                        .flatten()
                }),
        };
        let Some(value) = value else { continue };
        let Some(alt) = node.children().find(|n| n.has_tag_name((RDF, "Alt"))) else {
            continue;
        };
        // A single default has no foreign language work to retain; the normal
        // writer canonicalizes it alongside the other owned properties.
        if alt
            .children()
            .filter(|n| n.has_tag_name((RDF, "li")))
            .all(|n| {
                n.attribute(("http://www.w3.org/XML/1998/namespace", "lang")) == Some("x-default")
            })
        {
            continue;
        }
        kept.entry(ns.to_string())
            .or_default()
            .insert(name.to_string());
        let items: Vec<_> = alt
            .children()
            .filter(|n| n.has_tag_name((RDF, "li")))
            .collect();
        let default = items.iter().find(|n| {
            n.attribute(("http://www.w3.org/XML/1998/namespace", "lang")) == Some("x-default")
        });
        let previous = default.and_then(|n| n.text()).unwrap_or_default();
        for item in &items {
            let is_default = Some(item) == default;
            // A clear affects only the displayed value; translated work survives.
            let synchronized = !value.is_empty()
                && default.is_some()
                && item.text().unwrap_or_default() == previous;
            if !is_default && !synchronized {
                continue;
            }
            if item.text().unwrap_or_default() == value {
                continue;
            }
            let raw = &base[item.range()];
            let (end, prefix, empty) = opening_tag(raw)?;
            let replacement = if empty {
                format!("{}>{}</{prefix}>", &raw[..end - 1], escape(value))
            } else {
                let close = raw
                    .rfind("</")
                    .context("Missing language item closing tag")?;
                format!("{}{}{}", &raw[..=end], escape(value), &raw[close..])
            };
            edit(item.range(), replacement)?;
        }
        if default.is_none() {
            let raw = &base[alt.range()];
            let (end, prefix, empty) = opening_tag(raw)?;
            let rdf_prefix = prefix.strip_suffix("Alt").unwrap_or("rdf:");
            let item = format!(
                "<{rdf_prefix}li xml:lang=\"x-default\">{}</{rdf_prefix}li>",
                escape(value)
            );
            if empty {
                let end = end - 1;
                edit(alt.range(), format!("{}>{item}</{prefix}>", &raw[..end]))?;
            } else {
                let at = alt.range().start + end + 1;
                edit(at..at, item)?;
            }
        }
    }
    edits.sort_by_key(|(range, _)| range.start);
    let mut out = String::new();
    let mut cursor = 0;
    for (range, replacement) in edits {
        out.push_str(&base[cursor..range.start]);
        out.push_str(&replacement);
        cursor = range.end;
    }
    out.push_str(&base[cursor..]);
    Ok((out, kept))
}

fn merge_packet(
    existing: Option<&str>,
    metadata: &Metadata,
    recipe: Option<&serde_json::Value>,
) -> Result<String> {
    metadata.validate()?;
    // While a correction is set, both dates are its own: an IPTC Date
    // Created the library holds is not written over it.
    let without_date_created;
    let metadata = if matches!(metadata.capture, CaptureWrite::Set(_))
        && metadata.iptc.contains_key("dateCreated")
    {
        let mut copy = metadata.clone();
        copy.iptc.remove("dateCreated");
        without_date_created = copy;
        &without_date_created
    } else {
        metadata
    };
    let base = existing.unwrap_or("<?xml version=\"1.0\" encoding=\"UTF-8\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"></rdf:RDF></x:xmpmeta>");
    let (patched, language_alternatives) = edit_language_alternatives(base, metadata)?;
    let base = patched.as_str();
    let doc = parse_packet(base)?;
    let root = doc
        .descendants()
        .find(|n| n.has_tag_name((RDF, "RDF")))
        .context("Missing rdf:RDF element")?;
    let root_text = &base[root.range()];
    ensure!(
        !root_text.trim_end().ends_with("/>"),
        "Self-closing RDF root needs expansion before editing"
    );
    let close = root.range().start + root_text.rfind("</").context("Missing RDF closing tag")?;
    let mut removals: Vec<std::ops::Range<usize>> = Vec::new();
    // The label in the sidecar's own words (`labels::for_sidecar`).
    let previous_label = property(root, XMP, "Label").unwrap_or_default();
    // Lightroom writes `photoshop:LabelColor` beside every label it sets;
    // Capture One never does. Rawtonic keeps that pair only where it is.
    let lightroom_label = property(root, PHOTOSHOP, "LabelColor").is_some();
    // Capture One reads an empty label as "unchanged" and brings its colour
    // back from the urgency it keeps beside the label; its own `None` clears
    // the tag. So a label cleared in a sidecar that holds an urgency and no
    // Lightroom label colour is written as `None` (on every later save too:
    // the previous label is then `None`). A photo that had no label keeps
    // none, and the urgency itself is never changed: it may be the
    // photographer's own.
    let cleared = !previous_label.trim().is_empty();
    let capture_one_none =
        cleared && !lightroom_label && property(root, PHOTOSHOP, "Urgency").is_some();
    let label = if metadata.label.is_empty() && capture_one_none {
        labels::NONE.to_string()
    } else {
        labels::for_sidecar(&metadata.label, &previous_label)
    };
    // Unchanged custom labels keep their exact source property (including
    // Capture One's Orange/Pink), rather than being rewritten in our form.
    let keep_label = !previous_label.is_empty()
        && labels::canonical(&previous_label).is_none()
        && previous_label.eq_ignore_ascii_case(&metadata.label);
    // IPTC fields this model has a value for replace the sidecar's; the
    // others stay as they are, so IPTC written by Lightroom or Capture One
    // before Rawtonic knew the field is never dropped.
    // The corrected capture time (`CaptureWrite`): set, it owns
    // `exif:DateTimeOriginal` and `photoshop:DateCreated`; reset, it removes
    // those that still hold the time it had (an IPTC Date Created the
    // library holds is written as any IPTC field).
    let holds = |namespace: &str, name: &str, time: &XmpDateTime| {
        property(root, namespace, name)
            .as_deref()
            .and_then(XmpDateTime::parse)
            .is_some_and(|value| value.same_moment(time))
    };
    let (own_original, own_created, corrected) = match &metadata.capture {
        CaptureWrite::Keep => (false, false, None),
        CaptureWrite::Set(time) => (true, true, Some(time)),
        CaptureWrite::Remove(time) => (
            holds(EXIF, "DateTimeOriginal", time),
            holds(PHOTOSHOP, "DateCreated", time) && !metadata.iptc.contains_key("dateCreated"),
            None,
        ),
    };
    let has_contact = IPTC_FIELDS
        .iter()
        .any(|(k, _, _, kind)| *kind == IptcKind::Contact && metadata.iptc.contains_key(*k));
    // Only keys actually held by the library are owned, including explicit
    // empty clears. This also applies to Keep library: an old catalog never
    // observed fields added to the model later and must not erase them.
    let managed = |namespace: Option<&str>, name: &str| {
        (managed(namespace, name) && !(keep_label && namespace == Some(XMP) && name == "Label"))
            || iptc_key(namespace, name).is_some_and(|k| metadata.iptc.contains_key(k))
            || (has_contact && namespace == Some(IPTC_CORE) && name == "CreatorContactInfo")
            || (own_original && namespace == Some(EXIF) && name == "DateTimeOriginal")
            || (own_created && namespace == Some(PHOTOSHOP) && name == "DateCreated")
    };
    let owned = |node: roxmltree::Node| {
        packet_property(node, Some(root))
            && managed(node.tag_name().namespace(), node.tag_name().name())
            && !(retained_language_array(node)
                && language_alternatives
                    .get(node.tag_name().namespace().unwrap_or_default())
                    .is_some_and(|names| names.contains(node.tag_name().name())))
    };
    // A description left with nothing but our removed properties goes as a
    // whole; otherwise every rewrite left an empty one behind and the sidecar
    // grew with each save. Foreign properties keep their description.
    let emptied = |node: roxmltree::Node| {
        node.has_tag_name((RDF, "Description"))
            && node.parent() == Some(root)
            && node.attributes().all(|attr| {
                managed(attr.namespace(), attr.name())
                    || (attr.namespace() == Some(RDF) && attr.name() == "about")
            })
            && node.children().all(|child| {
                if child.is_element() {
                    owned(child)
                } else {
                    child.text().is_none_or(|text| text.trim().is_empty())
                }
            })
    };
    let removed = |node: roxmltree::Node| owned(node) || emptied(node);
    let mut elements = root
        .descendants()
        .skip(1)
        .filter(|n| n.is_element())
        .peekable();
    while let Some(node) = elements.next() {
        if removed(node) {
            let range = node.range();
            // Skip its subtree. In particular, avoid rechecking every child of
            // a wide Description whenever we encounter one of its descendants.
            while elements.next_if(|n| n.range().start < range.end).is_some() {}
            removals.push(range);
            continue;
        }
        for attr in node.attributes() {
            if node.has_tag_name((RDF, "Description"))
                && node.parent() == Some(root)
                && managed(attr.namespace(), attr.name())
            {
                removals.push(attr.range());
            }
        }
    }
    removals.sort_by_key(|r| r.start);
    let mut out = String::new();
    let mut cursor = 0;
    for range in removals {
        if range.start >= cursor {
            out.push_str(&base[cursor..range.start]);
            cursor = range.end;
        }
    }
    out.push_str(&base[cursor..close]);
    // Line breaks around the replaced description would otherwise pile up.
    out.truncate(out.trim_end().len());
    // Lightroom's label colour beside the name and the pick flag other
    // applications read.
    let mut shared = format!(" xmpDM:pick=\"{}\"", metadata.flag);
    if metadata.flag != 0 {
        shared.push_str(&format!(" xmpDM:good=\"{}\"", metadata.flag > 0));
    }
    let mut photoshop = String::new();
    if let Some(colour) = labels::canonical(&metadata.label).filter(|_| lightroom_label) {
        photoshop.push_str(&format!(
            " photoshop:LabelColor=\"{}\"",
            colour.to_lowercase()
        ));
    }
    let namespaces = iptc_namespaces(metadata);
    if (!photoshop.is_empty() || corrected.is_some()) && namespaces.is_empty() {
        shared.push_str(&format!(" xmlns:photoshop=\"{PHOTOSHOP}\""));
    }
    if corrected.is_some() {
        shared.push_str(&format!(" xmlns:exif=\"{EXIF}\""));
    }
    let label_attribute = if keep_label {
        String::new()
    } else {
        format!(" xmp:Label=\"{}\"", escape(&label))
    };
    out.push_str(&format!("\n<rdf:Description xmlns:rdf=\"{RDF}\" xmlns:xmp=\"{XMP}\" xmlns:dc=\"{DC}\" xmlns:lr=\"{LR}\" xmlns:rawtonic=\"{RT}\" xmlns:xmpDM=\"{XMP_DM}\"{namespaces} rdf:about=\"\" xmp:Rating=\"{}\"{label_attribute} rawtonic:Flag=\"{}\"{shared}{photoshop}>", metadata.rating, metadata.flag));
    for (tag, val) in [
        ("title", &metadata.title),
        ("description", &metadata.description),
        ("rights", &metadata.copyright),
    ] {
        if language_alternatives
            .get(DC)
            .is_some_and(|names| names.contains(tag))
        {
            continue;
        }
        out.push_str(&format!(
            "<dc:{tag}><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:{tag}>",
            escape(val)
        ));
    }
    // Several creators ("A; B", as read) go back as entries of their own.
    out.push_str("<dc:creator><rdf:Seq>");
    let mut creators: Vec<&str> = metadata
        .creator
        .split(';')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .collect();
    if creators.is_empty() {
        creators.push("");
    }
    for creator in creators {
        out.push_str(&format!("<rdf:li>{}</rdf:li>", escape(creator)));
    }
    out.push_str("</rdf:Seq></dc:creator>");
    // The contact structure is rewritten as a whole; its fields this model
    // does not set keep the sidecar's values.
    let kept_contact: BTreeMap<String, String> = if has_contact {
        read_xmp(base)
            .map(|(old, _)| old.iptc)
            .unwrap_or_default()
            .into_iter()
            .filter(|(k, _)| iptc_field(k).is_some_and(|(_, _, kind)| kind == IptcKind::Contact))
            .collect()
    } else {
        BTreeMap::new()
    };
    // The structure is rewritten (`has_contact`): what other applications
    // keep in it goes along.
    let foreign = if has_contact {
        foreign_contact(base, root)?
    } else {
        ForeignContact::default()
    };
    let mut remaining = metadata.clone();
    for (key, ns, name, _) in IPTC_FIELDS {
        if language_alternatives
            .get(*ns)
            .is_some_and(|names| names.contains(*name))
        {
            remaining.iptc.remove(*key);
        }
    }
    out.push_str(&iptc_elements(&remaining, &kept_contact, &foreign));
    if let Some(time) = corrected {
        let value = escape(&time.to_xmp());
        out.push_str(&format!(
            "<exif:DateTimeOriginal>{value}</exif:DateTimeOriginal><photoshop:DateCreated>{value}</photoshop:DateCreated>"
        ));
    }
    // Every level of a hierarchical keyword is a term of `dc:subject` and
    // the keyword itself an entry of `lr:hierarchicalSubject`, as Lightroom
    // writes them; a hierarchy in `dc:subject` would be one odd keyword there.
    let terms = subject_terms(&metadata.keywords);
    let keywords: Vec<&str> = metadata.keywords.iter().map(String::as_str).collect();
    for (tag, values) in [("dc:subject", terms), ("lr:hierarchicalSubject", keywords)] {
        out.push_str(&format!("<{tag}><rdf:Bag>"));
        for value in values {
            out.push_str(&format!("<rdf:li>{}</rdf:li>", escape(value)));
        }
        out.push_str(&format!("</rdf:Bag></{tag}>"));
    }
    if let Some(recipe) = recipe {
        out.push_str(&format!(
            "<rawtonic:Recipe>{}</rawtonic:Recipe>",
            escape(&serde_json::to_string(recipe)?)
        ));
    }
    out.push_str("</rdf:Description>\n");
    out.push_str(&lightroom_hdr_description(root, recipe));
    out.push_str(&base[close..]);
    // Refuse to persist if our preservation logic produced malformed XML.
    read_xmp(&out)?;
    Ok(out)
}

/// The Lightroom HDR settings the recipe carries (`LIGHTROOM_HDR_KEY`) as a
/// `crs:` description of their own, for those the sidecar does not hold
/// already (a setting in the packet is Lightroom's and stays as it is).
fn lightroom_hdr_description(root: roxmltree::Node, recipe: Option<&serde_json::Value>) -> String {
    let Some(settings) = recipe
        .and_then(|r| r.pointer(&format!("/adjustments/{LIGHTROOM_HDR_KEY}")))
        .and_then(serde_json::Value::as_object)
    else {
        return String::new();
    };
    let mut attributes = String::new();
    for (name, value) in settings {
        if !is_lightroom_hdr_name(name) || property(root, CRS, name).is_some() {
            continue;
        }
        let Some(value) = value.as_str() else {
            continue;
        };
        attributes.push_str(&format!(" crs:{name}=\"{}\"", escape(value)));
    }
    if attributes.is_empty() {
        return String::new();
    }
    format!(
        "<rdf:Description xmlns:rdf=\"{RDF}\" xmlns:crs=\"{CRS}\" rdf:about=\"\"{attributes}/>\n"
    )
}

/// The XMP packet embedded in exported images: the descriptive metadata a
/// recipient should see (rating, label, title, caption, creator, copyright,
/// keywords) and the creating tool. Culling flags and the recipe stay in the
/// session. Keywords go to `dc:subject` as single terms, every level of a
/// hierarchical `A|B|C` keyword included, and hierarchical keywords also to
/// `lr:hierarchicalSubject`, as Lightroom exports them.
pub fn export_xmp(metadata: &Metadata, creator_tool: &str) -> Result<String, MetadataError> {
    export_xmp_with_source(metadata, creator_tool, None)
}

/// `export_xmp` with an IPTC Digital Source Type (`Iptc4xmpExt:DigitalSourceType`).
pub fn export_xmp_with_source(
    metadata: &Metadata,
    creator_tool: &str,
    digital_source_type: Option<&str>,
) -> Result<String, MetadataError> {
    Ok(export_packet(metadata, creator_tool, digital_source_type)?)
}

fn export_packet(
    metadata: &Metadata,
    creator_tool: &str,
    digital_source_type: Option<&str>,
) -> Result<String> {
    metadata.validate()?;
    ensure!(
        !creator_tool.chars().any(|c| c < '\u{20}'),
        "Creator tool contains control characters"
    );
    let mut out = String::from(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">",
    );
    out.push_str(&format!(
        "<rdf:RDF xmlns:rdf=\"{RDF}\"><rdf:Description rdf:about=\"\" xmlns:xmp=\"{XMP}\" xmlns:dc=\"{DC}\" xmlns:lr=\"{LR}\"{} xmp:CreatorTool=\"{}\"",
        iptc_namespaces(metadata),
        escape(creator_tool)
    ));
    if let Some(source) = digital_source_type {
        if !iptc_namespaces(metadata).contains("xmlns:Iptc4xmpExt=") {
            out.push_str(&format!(" xmlns:Iptc4xmpExt=\"{IPTC_EXT}\""));
        }
        out.push_str(&format!(
            " Iptc4xmpExt:DigitalSourceType=\"{}\"",
            escape(source)
        ));
    }
    if metadata.rating > 0 {
        out.push_str(&format!(" xmp:Rating=\"{}\"", metadata.rating));
    }
    if !metadata.label.is_empty() {
        out.push_str(&format!(" xmp:Label=\"{}\"", escape(&metadata.label)));
    }
    out.push('>');
    for (tag, value) in [
        ("title", &metadata.title),
        ("description", &metadata.description),
        ("rights", &metadata.copyright),
    ] {
        if !value.trim().is_empty() {
            out.push_str(&format!(
                "<dc:{tag}><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:{tag}>",
                escape(value)
            ));
        }
    }
    if !metadata.creator.trim().is_empty() {
        out.push_str(&format!(
            "<dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>",
            escape(&metadata.creator)
        ));
    }
    let mut export_metadata = metadata.clone();
    if digital_source_type.is_some() {
        export_metadata.iptc.remove("digitalSourceType");
    }
    out.push_str(&iptc_elements(
        &export_metadata,
        &BTreeMap::new(),
        &ForeignContact::default(),
    ));
    let mut terms: Vec<&str> = Vec::new();
    for term in metadata
        .keywords
        .iter()
        .flat_map(|k| k.split('|'))
        .map(str::trim)
    {
        if !term.is_empty() && !terms.contains(&term) {
            terms.push(term);
        }
    }
    let hierarchical: Vec<&String> = metadata
        .keywords
        .iter()
        .filter(|k| k.contains('|'))
        .collect();
    for (tag, values) in [
        (
            "dc:subject",
            terms.iter().map(|t| escape(t)).collect::<Vec<_>>(),
        ),
        (
            "lr:hierarchicalSubject",
            hierarchical.iter().map(|k| escape(k)).collect(),
        ),
    ] {
        if !values.is_empty() {
            out.push_str(&format!("<{tag}><rdf:Bag>"));
            for value in values {
                out.push_str(&format!("<rdf:li>{value}</rdf:li>"));
            }
            out.push_str(&format!("</rdf:Bag></{tag}>"));
        }
    }
    out.push_str("</rdf:Description></rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>");
    roxmltree::Document::parse(&out)?;
    Ok(out)
}

/// expected_hash is the last observed digest, or None if the packet was
/// absent. Conflicts never overwrite
/// (`MetadataError::XmpConflict`), and neither is a read-only sidecar replaced: a locked
/// file stays as it is and the write fails.
pub fn write_xmp(
    path: &Path,
    metadata: &Metadata,
    recipe: Option<&serde_json::Value>,
    expected_hash: Option<&str>,
) -> Result<String, MetadataError> {
    write_xmp_announced(path, metadata, recipe, expected_hash, |_| Ok(()))
}

/// `write_xmp` that hands `announce` the digest of the sidecar it is about
/// to publish, after every check and before the file is replaced: the
/// caller records it durably, so a crash between the publish and the
/// caller's commit of that digest is recognisable afterwards (the sidecar
/// on disk then has the announced digest). An error from `announce` stops
/// the write with the sidecar untouched.
pub fn write_xmp_announced(
    path: &Path,
    metadata: &Metadata,
    recipe: Option<&serde_json::Value>,
    expected_hash: Option<&str>,
    announce: impl FnOnce(&str) -> Result<()>,
) -> Result<String, MetadataError> {
    let existing = match read_xmp_text(path) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let still_expected = match (&existing, expected_hash) {
        (Some(packet), Some(expected)) => rawtonic_fs::sha256_hex(packet.as_bytes()) == expected,
        (None, None) => true,
        _ => false,
    };
    if !still_expected {
        return Err(MetadataError::XmpConflict);
    }
    if existing.is_some() && fs::metadata(path)?.permissions().readonly() {
        return Err(anyhow::anyhow!("The XMP sidecar is read-only").into());
    }
    let merged = merge_xmp(existing.as_deref(), metadata, recipe)?;
    let hash = rawtonic_fs::sha256_hex(merged.as_bytes());
    announce(&hash)?;
    if !rawtonic_fs::write_if_unchanged(
        path,
        existing.as_deref().map(str::as_bytes),
        merged.as_bytes(),
    )? {
        return Err(MetadataError::XmpConflict);
    }
    Ok(hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xmp_changed_after_the_merge_wins_over_the_announced_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.xmp");
        let hash = write_xmp(&path, &Metadata::default(), None, None).unwrap();
        let newer = merge_xmp(
            None,
            &Metadata {
                rating: 4,
                ..Metadata::default()
            },
            None,
        )
        .unwrap();
        let result = write_xmp_announced(&path, &Metadata::default(), None, Some(&hash), |_| {
            rawtonic_fs::atomic_write(&path, &newer)
        });
        assert!(matches!(result, Err(MetadataError::XmpConflict)));
        assert_eq!(fs::read_to_string(path).unwrap(), newer);
    }

    /// An empty file (what a crash can leave where a new sidecar was being
    /// published) is written over only by a caller that saw it empty.
    #[test]
    fn an_empty_sidecar_gets_a_packet_only_when_it_was_expected_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.xmp");
        fs::write(&path, "").unwrap();
        let metadata = Metadata {
            rating: 3,
            ..Metadata::default()
        };
        let refused = write_xmp(&path, &metadata, None, None);
        assert!(matches!(refused, Err(MetadataError::XmpConflict)));
        assert_eq!(fs::read(&path).unwrap(), b"");
        write_xmp(&path, &metadata, None, Some(&rawtonic_fs::sha256_hex(b""))).unwrap();
        let packet = fs::read_to_string(&path).unwrap();
        assert_eq!(read_xmp(&packet).unwrap().0.rating, 3);
    }

    #[test]
    fn packet_edges_keep_foreign_subtrees_and_duplicates() {
        let nested = "<f:box><dc:title><rdf:Alt><rdf:li xml:lang='fr'>Nested</rdf:li></rdf:Alt></dc:title></f:box>";
        let source = format!(
            "<rdf:RDF xmlns:rdf='{RDF}' xmlns:dc='{DC}' xmlns:f='urn:foreign'><rdf:Description dc:title='stale'><dc:title>stale</dc:title><dc:title><rdf:Alt><rdf:li xml:lang='x-default' f:q='qualifier'>Old</rdf:li><rdf:li xml:lang='fr'>French</rdf:li></rdf:Alt></dc:title>{nested}</rdf:Description></rdf:RDF>"
        );
        let metadata = Metadata {
            title: "New".into(),
            ..Metadata::default()
        };
        let out = merge_xmp(Some(&source), &metadata, None).unwrap();
        assert!(out.contains(nested), "{out}");
        assert!(!out.contains("stale"), "{out}");
        assert_eq!(read_xmp(&out).unwrap().0.title, "New");
        assert!(out.contains("f:q='qualifier'>New</rdf:li>"), "{out}");
        roxmltree::Document::parse(&out).unwrap();
    }

    #[test]
    fn packet_edges_parse_quoted_tag_boundaries() {
        for item in [
            "<rdf:li xml:lang='x-default' f:q='a > b'>Old</rdf:li>",
            "<rdf:li xml:lang='x-default' f:q='a > b'/>",
            "",
        ] {
            let source = format!(
                "<rdf:RDF xmlns:rdf='{RDF}' xmlns:dc='{DC}' xmlns:f='urn:foreign'><rdf:Description><dc:title><rdf:Alt f:q='a > b'>{item}<rdf:li xml:lang='fr'>French</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF>"
            );
            let metadata = Metadata {
                title: "New".into(),
                ..Metadata::default()
            };
            let out = merge_xmp(Some(&source), &metadata, None).unwrap();
            assert_eq!(read_xmp(&out).unwrap().0.title, "New", "{out}");
            assert!(out.contains("<rdf:Alt f:q='a > b'>"), "{out}");
            assert!(
                out.contains("<rdf:li xml:lang='fr'>French</rdf:li>"),
                "{out}"
            );
            if !item.is_empty() {
                assert!(out.contains("f:q='a > b'>New</rdf:li>"), "{out}");
            }
        }
    }

    #[test]
    fn invalid_metadata_leaves_sidecar_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.xmp");
        let source = merge_xmp(None, &Metadata::default(), None).unwrap();
        fs::write(&path, &source).unwrap();
        let metadata = Metadata {
            title: "bad\u{1}text".into(),
            ..Metadata::default()
        };
        assert!(write_xmp(&path, &metadata, None, None).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), source);
    }

    #[test]
    fn missing_or_nonfirst_default_does_not_replace_translations() {
        for array in [
            "<r:li xml:lang='fr'>Bonjour</r:li>",
            "<r:li xml:lang='fr'>Bonjour</r:li><r:li xml:lang='x-default'/>",
        ] {
            let source = format!(
                "<r:RDF xmlns:r='{RDF}'><r:Description xmlns:d='{DC}'><d:title><r:Alt>{array}</r:Alt></d:title></r:Description></r:RDF>"
            );
            let metadata = Metadata {
                title: "Edited".into(),
                ..Metadata::default()
            };
            let result = merge_xmp(Some(&source), &metadata, None).unwrap();
            assert!(result.contains("<r:li xml:lang='fr'>Bonjour</r:li>"));
            assert_eq!(read_xmp(&result).unwrap().0.title, "Edited");
            let cleared = merge_xmp(Some(&result), &Metadata::default(), None).unwrap();
            assert_eq!(read_xmp(&cleared).unwrap().0.title, "");
            assert!(cleared.contains("<r:li xml:lang='fr'>Bonjour</r:li>"));
        }
    }

    #[test]
    fn language_alternatives_survive_edits_and_clears() {
        for (ns, field, key) in [
            (DC, "title", "title"),
            (DC, "description", "description"),
            (DC, "rights", "rights"),
            (XMP_RIGHTS, "UsageTerms", "usageTerms"),
            (IPTC_EXT, "Event", "event"),
        ] {
            let french = "<r:li xml:lang='fr'>Un &amp; deux</r:li>";
            let german = "<r:li xml:lang='de-DE'>Deutsch</r:li>";
            let source = format!(
                "<r:RDF xmlns:r='{RDF}'><r:Description xmlns:p='{ns}'><p:{field}><r:Alt><r:li xml:lang='x-default'>Old</r:li><r:li xml:lang='en'>Old</r:li>{german}{french}</r:Alt></p:{field}><p:Unknown>keep</p:Unknown></r:Description></r:RDF>"
            );
            let (mut metadata, _) = read_xmp(&source).unwrap();
            for value in ["New & value", ""] {
                match key {
                    "title" => metadata.title = value.into(),
                    "description" => metadata.description = value.into(),
                    "rights" => metadata.copyright = value.into(),
                    _ => {
                        metadata.iptc.insert(key.into(), value.into());
                    }
                }
                let result = merge_xmp(Some(&source), &metadata, None).unwrap();
                assert!(result.contains(french));
                assert!(result.contains(german));
                assert!(result.contains("<p:Unknown>keep</p:Unknown>"));
                let doc = roxmltree::Document::parse(&result).unwrap();
                let items: Vec<_> = doc
                    .descendants()
                    .filter(|n| {
                        n.has_tag_name((RDF, "li"))
                            && n.parent().is_some_and(|p| p.has_tag_name((RDF, "Alt")))
                    })
                    .collect();
                let text = |lang| {
                    items
                        .iter()
                        .find(|n| {
                            n.attribute(("http://www.w3.org/XML/1998/namespace", "lang"))
                                == Some(lang)
                        })
                        .unwrap()
                        .text()
                        .unwrap_or_default()
                };
                assert_eq!(text("x-default"), value);
                assert_eq!(text("en"), if value.is_empty() { "Old" } else { value });
                let again = merge_xmp(Some(&result), &metadata, None).unwrap();
                assert_eq!(result, again);
            }
        }
    }

    #[test]
    fn a_changed_sidecar_is_a_typed_conflict_and_stays_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.xmp");
        let hash = write_xmp(&path, &Metadata::default(), None, None).unwrap();
        std::fs::write(&path, "changed elsewhere").unwrap();
        let error = write_xmp(&path, &Metadata::default(), None, Some(&hash)).unwrap_err();
        assert!(matches!(error, MetadataError::XmpConflict), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed elsewhere");
    }

    #[test]
    fn a_packet_carries_a_flag_only_with_rawtonics_property_or_a_rejection() {
        let packet = |attrs: &str| {
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"><rdf:Description xmlns:xmp="{XMP}" xmlns:rawtonic="{RT}" {attrs}/></rdf:RDF></x:xmpmeta>"#
            )
        };
        assert!(!carries_flag(&packet(r#"xmp:Rating="3""#)).unwrap());
        assert!(carries_flag(&packet(r#"xmp:Rating="-1""#)).unwrap());
        assert!(carries_flag(&packet(r#"xmp:Rating="3" rawtonic:Flag="0""#)).unwrap());
        let written = merge_xmp(None, &Metadata::default(), None).unwrap();
        assert!(carries_flag(&written).unwrap());
    }

    #[test]
    fn explicitly_clearing_contact_keeps_foreign_properties_inside_its_structure() {
        let packet = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"><rdf:Description rdf:about="" xmlns:Iptc4xmpCore="{IPTC_CORE}" xmlns:other="https://example.invalid/other/"><Iptc4xmpCore:CreatorContactInfo rdf:parseType="Resource"><Iptc4xmpCore:CiEmailWork>someone@example.invalid</Iptc4xmpCore:CiEmailWork><other:Pager>123</other:Pager></Iptc4xmpCore:CreatorContactInfo></rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let mut cleared = Metadata::default();
        cleared.iptc.insert("creatorEmail".into(), String::new());
        let replaced = merge_xmp(Some(&packet), &cleared, None).unwrap();
        assert!(!replaced.contains("someone@"), "{replaced}");
        assert!(
            replaced.contains("<other:Pager>123</other:Pager>"),
            "{replaced}"
        );
        assert!(read_xmp(&replaced).unwrap().0.iptc.is_empty());
        // An absent key preserves the sidecar's contact field.
        let kept = merge_xmp(Some(&packet), &Metadata::default(), None).unwrap();
        assert!(kept.contains("someone@"), "{kept}");
    }

    #[test]
    fn rewriting_the_contact_structure_keeps_foreign_properties_inside_it() {
        for structure in [
            r#"<Iptc4xmpCore:CreatorContactInfo rdf:parseType="Resource" other:Note="n"><Iptc4xmpCore:CiEmailWork>someone@example.invalid</Iptc4xmpCore:CiEmailWork><other:Pager>123</other:Pager></Iptc4xmpCore:CreatorContactInfo>"#,
            r#"<Iptc4xmpCore:CreatorContactInfo><rdf:Description other:Note="n"><Iptc4xmpCore:CiEmailWork>someone@example.invalid</Iptc4xmpCore:CiEmailWork><other:Pager>123</other:Pager></rdf:Description></Iptc4xmpCore:CreatorContactInfo>"#,
        ] {
            let packet = format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"><rdf:Description rdf:about="" xmlns:Iptc4xmpCore="{IPTC_CORE}" xmlns:other="https://example.invalid/other/">{structure}</rdf:Description></rdf:RDF></x:xmpmeta>"#
            );
            // As Use XMP reads it, written back with the library's metadata.
            let mut meta = read_xmp(&packet).unwrap().0;
            meta.set_iptc("creatorPhone", "+1 555");
            let written = merge_xmp(Some(&packet), &meta, None).unwrap();
            let doc = roxmltree::Document::parse(&written).unwrap();
            let pager = doc
                .descendants()
                .find(|n| n.has_tag_name(("https://example.invalid/other/", "Pager")))
                .unwrap_or_else(|| panic!("{written}"));
            assert_eq!(pager.text(), Some("123"));
            assert!(
                doc.descendants()
                    .any(|n| n.attribute(("https://example.invalid/other/", "Note")) == Some("n"))
            );
            let read = read_xmp(&written).unwrap().0;
            assert_eq!(
                read.iptc.get("creatorEmail").map(String::as_str),
                Some("someone@example.invalid")
            );
            assert_eq!(
                read.iptc.get("creatorPhone").map(String::as_str),
                Some("+1 555")
            );
            assert_eq!(
                doc.descendants()
                    .filter(|n| n.has_tag_name((IPTC_CORE, "CreatorContactInfo")))
                    .count(),
                1,
                "{written}"
            );
        }
    }

    #[test]
    fn contact_properties_keep_the_namespaces_of_a_nested_description() {
        let packet = |inner: &str| {
            format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"><rdf:Description rdf:about="" xmlns:Iptc4xmpCore="{IPTC_CORE}" xmlns:other="https://example.invalid/other/"><Iptc4xmpCore:CreatorContactInfo other:Note="n">{inner}</Iptc4xmpCore:CreatorContactInfo></rdf:Description></rdf:RDF></x:xmpmeta>"#
            )
        };
        let mut meta = Metadata::default();
        meta.set_iptc("creatorPhone", "+1 555");
        // Declared on the nested description, also shadowing an outer prefix.
        let nested = packet(
            r#"<rdf:Description xmlns:inner="https://example.invalid/inner/"><inner:Thing>t</inner:Thing><Iptc4xmpCore:CiEmailWork>someone@example.invalid</Iptc4xmpCore:CiEmailWork></rdf:Description>"#,
        );
        let written = merge_xmp(Some(&nested), &meta, None).unwrap();
        let doc = roxmltree::Document::parse(&written).unwrap();
        assert!(
            doc.descendants()
                .any(|n| n.has_tag_name(("https://example.invalid/inner/", "Thing"))),
            "{written}"
        );
        assert!(
            doc.descendants()
                .any(|n| n.attribute(("https://example.invalid/other/", "Note")) == Some("n"))
        );
        let shadowing = packet(
            r#"<rdf:Description xmlns:other="https://example.invalid/elsewhere/"><other:Thing>t</other:Thing></rdf:Description>"#,
        );
        assert!(
            merge_xmp(Some(&shadowing), &meta, None).is_err(),
            "fails closed"
        );
    }

    #[test]
    fn a_rejected_rating_wins_over_a_pick_in_any_order() {
        for attrs in [
            r#"xmp:Rating="-1" rawtonic:Flag="1""#,
            r#"rawtonic:Flag="1" xmp:Rating="-1""#,
        ] {
            let packet = format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"><rdf:Description xmlns:xmp="{XMP}" xmlns:rawtonic="{RT}" {attrs}/></rdf:RDF></x:xmpmeta>"#
            );
            assert_eq!(read_xmp(&packet).unwrap().0.flag, -1, "{attrs}");
        }
    }

    #[test]
    fn export_packet_can_mark_generated_areas() {
        let packet = export_xmp_with_source(
            &Metadata::default(),
            "Rawtonic",
            Some(DIGITAL_SOURCE_COMPOSITE_AI),
        )
        .unwrap();
        let doc = roxmltree::Document::parse(&packet).unwrap();
        let description = doc
            .descendants()
            .find(|n| n.has_tag_name((RDF, "Description")))
            .unwrap();
        assert_eq!(
            description.attribute((IPTC_EXT, "DigitalSourceType")),
            Some(DIGITAL_SOURCE_COMPOSITE_AI)
        );
        let plain = export_xmp(&Metadata::default(), "Rawtonic").unwrap();
        assert!(!plain.contains("DigitalSourceType"));
    }

    #[test]
    fn export_packet_carries_descriptive_metadata_only() {
        let meta = Metadata {
            rating: 4,
            flag: 1,
            label: "Green".into(),
            keywords: vec![
                "Places|Germany|Berlin".into(),
                "Berlin".into(),
                "A & B".into(),
            ],
            title: "Title <1>".into(),
            description: "Caption".into(),
            creator: "Jane Example".into(),
            copyright: "© 2026 Jane Example".into(),
            ..Default::default()
        };
        let packet = export_xmp(&meta, "Rawtonic 0.1.0").unwrap();
        assert!(packet.starts_with("<?xpacket begin=\"\u{feff}\""));
        assert!(packet.ends_with("<?xpacket end=\"w\"?>"));
        assert!(packet.contains("xmp:CreatorTool=\"Rawtonic 0.1.0\""));
        assert!(!packet.contains("Flag") && !packet.contains("Recipe"));
        assert!(packet.contains(
            "<dc:subject><rdf:Bag><rdf:li>Places</rdf:li><rdf:li>Germany</rdf:li><rdf:li>Berlin</rdf:li><rdf:li>A &amp; B</rdf:li></rdf:Bag></dc:subject>"
        ));
        assert!(packet.contains(
            "<lr:hierarchicalSubject><rdf:Bag><rdf:li>Places|Germany|Berlin</rdf:li></rdf:Bag></lr:hierarchicalSubject>"
        ));
        let (read, recipe) = read_xmp(&packet).unwrap();
        assert_eq!(recipe, None);
        assert_eq!(
            (
                read.rating,
                read.flag,
                read.label.as_str(),
                read.title.as_str()
            ),
            (4, 0, "Green", "Title <1>")
        );
        assert_eq!(
            (
                read.description.as_str(),
                read.creator.as_str(),
                read.copyright.as_str()
            ),
            ("Caption", "Jane Example", "© 2026 Jane Example")
        );
    }

    /// Keyword hierarchies in sidecars other applications write, as each
    /// writes them (hand-made in their layout, not produced by them):
    /// Lightroom Classic and Bridge list every assigned keyword's path in
    /// `lr:hierarchicalSubject` and every level in `dc:subject`; Capture One
    /// lists the parents' paths too. Each comes in as the tree it holds and
    /// is written back in the same form.
    #[test]
    fn lightroom_capture_one_and_bridge_hierarchies_round_trip() {
        let lightroom = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0-c000 1.000000, 0000/00/00-00:00:00        ">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   xmp:Rating="3"
   crs:Exposure2012="+0.50">
   <dc:subject>
    <rdf:Bag>
     <rdf:li>alps</rdf:li>
     <rdf:li>europe</rdf:li>
     <rdf:li>holiday</rdf:li>
     <rdf:li>places</rdf:li>
    </rdf:Bag>
   </dc:subject>
   <lr:hierarchicalSubject>
    <rdf:Bag>
     <rdf:li>holiday</rdf:li>
     <rdf:li>places|europe|alps</rdf:li>
    </rdf:Bag>
   </lr:hierarchicalSubject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;
        let capture_one = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:lr="http://ns.adobe.com/lightroom/1.0/" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="2"><dc:subject><rdf:Bag><rdf:li>Animals</rdf:li><rdf:li>Dogs</rdf:li><rdf:li>Beagle</rdf:li></rdf:Bag></dc:subject><lr:hierarchicalSubject><rdf:Bag><rdf:li>Animals</rdf:li><rdf:li>Animals|Dogs</rdf:li><rdf:li>Animals|Dogs|Beagle</rdf:li></rdf:Bag></lr:hierarchicalSubject></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;
        let bridge = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:lr="http://ns.adobe.com/lightroom/1.0/"><dc:subject><rdf:Bag><rdf:li>Events</rdf:li><rdf:li>Wedding</rdf:li><rdf:li>portrait</rdf:li></rdf:Bag></dc:subject><lr:hierarchicalSubject><rdf:Bag><rdf:li>Events | Wedding</rdf:li></rdf:Bag></lr:hierarchicalSubject></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        for (text, expected) in [
            (lightroom, vec!["holiday", "places|europe|alps"]),
            (
                capture_one,
                vec!["Animals", "Animals|Dogs", "Animals|Dogs|Beagle"],
            ),
            // Bridge's spaces around `|` are not part of the levels; a
            // `dc:subject` term no path holds stays a keyword of its own.
            (bridge, vec!["Events|Wedding", "portrait"]),
        ] {
            let (meta, _) = read_xmp(text).unwrap();
            assert_eq!(meta.keywords, expected);
            let written = merge_xmp(Some(text), &meta, None).unwrap();
            assert_eq!(read_xmp(&written).unwrap().0.keywords, expected);
            // Every level once in `dc:subject`, as the other applications read it.
            let subject = &written[written.find("<dc:subject>").unwrap()..];
            let subject = &subject[..subject.find("</dc:subject>").unwrap()];
            let distinct: std::collections::BTreeSet<&str> =
                expected.iter().flat_map(|k| k.split('|')).collect();
            assert_eq!(
                subject.matches("<rdf:li>").count(),
                distinct.len(),
                "{written}"
            );
        }
    }

    #[test]
    fn export_packet_without_session_metadata_names_only_the_tool() {
        let packet = export_xmp(&Metadata::default(), "Rawtonic 0.1.0").unwrap();
        assert!(packet.contains("xmp:CreatorTool=\"Rawtonic 0.1.0\">"));
        for absent in [
            "Rating",
            "Label",
            "dc:title",
            "dc:creator",
            "dc:subject",
            "hierarchical",
        ] {
            assert!(!packet.contains(absent), "{absent}");
        }
        assert_eq!(read_xmp(&packet).unwrap().0, Metadata::default());
    }

    #[test]
    fn roundtrip_and_preserve_foreign_namespaces() {
        let text = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" xmp:Rating="2" crs:Exposure2012="1.25"><crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 0</rdf:li></rdf:Seq></crs:ToneCurvePV2012></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let meta = Metadata {
            rating: 5,
            flag: 1,
            label: "Red".into(),
            keywords: vec!["Jobs|Acme & Zürich".into()],
            title: "A < B".into(),
            ..Default::default()
        };
        let recipe = serde_json::json!({"schema_version": 1, "adjustments": {"exposure": 0.75}});
        let result = merge_xmp(Some(text), &meta, Some(&recipe)).unwrap();
        assert!(result.contains("crs:Exposure2012=\"1.25\""));
        assert!(result.contains(
            "<crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 0</rdf:li></rdf:Seq></crs:ToneCurvePV2012>"
        ));
        assert_eq!(
            read_xmp(&result).unwrap(),
            (meta.clone(), Some(recipe.clone()))
        );
        assert_eq!(
            read_xmp(&merge_xmp(Some(&result), &meta, Some(&recipe)).unwrap())
                .unwrap()
                .0,
            meta
        );
    }
    const HDR_KEYS: [(&str, &str); 9] = [
        ("HDREditMode", "1"),
        ("HDRMaxValue", "4.000000"),
        ("SDRBrightness", "+12"),
        ("SDRContrast", "-5"),
        ("SDRClarity", "0"),
        ("SDRHighlights", "-30"),
        ("SDRShadows", "+20"),
        ("SDRWhites", "0"),
        ("SDRBlend", "0.5"),
    ];

    fn hdr_sidecar() -> String {
        let attrs: String = HDR_KEYS
            .iter()
            .map(|(k, v)| format!(" crs:{k}=\"{v}\""))
            .collect();
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="{CRS}" crs:Exposure2012="1.25"{attrs}/></rdf:RDF></x:xmpmeta>"#
        )
    }

    fn hdr_values(packet: &str) -> Vec<Option<String>> {
        let doc = roxmltree::Document::parse(packet).unwrap();
        let root = doc.root_element();
        HDR_KEYS
            .iter()
            .map(|(k, _)| property(root, CRS, k))
            .collect()
    }

    #[test]
    fn lightroom_hdr_keys_survive_an_edit_and_a_second_write() {
        let source = hdr_sidecar();
        let expected: Vec<Option<String>> =
            HDR_KEYS.iter().map(|(_, v)| Some(v.to_string())).collect();
        let recipe = serde_json::json!({"adjustments": {"exposure": 0.75}});
        let meta = Metadata {
            rating: 3,
            ..Default::default()
        };
        let written = merge_xmp(Some(&source), &meta, Some(&recipe)).unwrap();
        assert_eq!(hdr_values(&written), expected);
        for (k, v) in HDR_KEYS {
            assert!(written.contains(&format!("crs:{k}=\"{v}\"")), "{k}");
        }
        let again = merge_xmp(Some(&written), &meta, Some(&recipe)).unwrap();
        assert_eq!(again, written);
    }

    #[test]
    fn lightroom_hdr_keys_of_the_recipe_are_written_to_a_sidecar_without_them() {
        let settings: serde_json::Map<String, serde_json::Value> = HDR_KEYS
            .iter()
            .map(|(k, v)| (k.to_string(), serde_json::json!(v)))
            .collect();
        let recipe =
            serde_json::json!({"adjustments": {"exposure": 0.5, LIGHTROOM_HDR_KEY: settings}});
        let meta = Metadata::default();
        let written = merge_xmp(None, &meta, Some(&recipe)).unwrap();
        let expected: Vec<Option<String>> =
            HDR_KEYS.iter().map(|(_, v)| Some(v.to_string())).collect();
        assert_eq!(hdr_values(&written), expected);
        // Read back: our recipe still carries them, a rewrite adds no copy.
        assert_eq!(read_xmp(&written).unwrap().1, Some(recipe.clone()));
        // The description is then the sidecar's (foreign) one: a rewrite
        // adds no copy, and from the second write on nothing moves.
        let again = merge_xmp(Some(&written), &meta, Some(&recipe)).unwrap();
        assert_eq!(hdr_values(&again), expected);
        assert_eq!(again.matches("crs:HDREditMode").count(), 1);
        assert_eq!(
            merge_xmp(Some(&again), &meta, Some(&recipe)).unwrap(),
            again
        );
        // What the sidecar holds (Lightroom's own, whatever its form) is
        // never overwritten: an edit made in Lightroom since the import
        // stays, and a conflict resolved to the sidecar cannot be undone by
        // the recipe's older value.
        let held = hdr_sidecar().replace("crs:HDRMaxValue=\"4.000000\"", "crs:HDRMaxValue=\"2\"");
        let merged = merge_xmp(Some(&held), &meta, Some(&recipe)).unwrap();
        assert_eq!(merged.matches("crs:HDRMaxValue").count(), 1);
        assert!(merged.contains("crs:HDRMaxValue=\"2\""));
        let element = held.replace(
            " crs:SDRBlend=\"0.5\"",
            "><crs:SDRBlend>0.9</crs:SDRBlend></rdf:Description><rdf:Description",
        );
        let merged = merge_xmp(Some(&element), &meta, Some(&recipe)).unwrap();
        assert_eq!(
            merged.matches("crs:SDRBlend").count(),
            2,
            "element and its end tag only"
        );
        assert!(merged.contains("<crs:SDRBlend>0.9</crs:SDRBlend>"));
        // A sidecar whose RDF prefix is not `rdf:` still takes the settings.
        let prefixed = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><r:RDF xmlns:r=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><r:Description r:about=\"\"/></r:RDF></x:xmpmeta>";
        let merged = merge_xmp(Some(prefixed), &meta, Some(&recipe)).unwrap();
        assert_eq!(hdr_values(&merged), expected);
    }

    #[test]
    fn recipes_without_hdr_keys_write_the_sidecar_as_before() {
        let recipe = serde_json::json!({"adjustments": {"exposure": 0.5}});
        let written = merge_xmp(None, &Metadata::default(), Some(&recipe)).unwrap();
        assert!(!written.contains("crs:") && !written.contains("camera-raw-settings"));
        // Not-hdr names are never written as crs properties.
        let bad = serde_json::json!({"adjustments": {LIGHTROOM_HDR_KEY: {"Exposure2012": "9", "HDR": "1", "HDRx y": "1"}}});
        let written = merge_xmp(None, &Metadata::default(), Some(&bad)).unwrap();
        assert!(!written.contains("crs:"));
    }

    #[test]
    fn sidecars_written_as_re_touch_are_read_and_rewritten_as_rawtonic() {
        // As the app wrote sidecars before the rename, with a foreign property.
        let former = r#"<?xml version="1.0" encoding="UTF-8"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" rdf:about="" crs:Exposure2012="0.5"/>
<rdf:Description xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:lr="http://ns.adobe.com/lightroom/1.0/" xmlns:retouch="https://retouch.photo/ns/1.0/" rdf:about="" xmp:Rating="4" xmp:Label="Green" retouch:Flag="1"><dc:subject><rdf:Bag><rdf:li>Job</rdf:li></rdf:Bag></dc:subject><retouch:Recipe>{&quot;adjustments&quot;:{&quot;exposure&quot;:0.25}}</retouch:Recipe></rdf:Description>
</rdf:RDF></x:xmpmeta>"#;
        let (meta, recipe) = read_xmp(former).unwrap();
        assert_eq!(
            (meta.rating, meta.flag, meta.label.as_str()),
            (4, 1, "Green")
        );
        assert_eq!(meta.keywords, vec!["Job".to_string()]);
        let recipe = recipe.expect("the former recipe is read");
        assert_eq!(
            recipe,
            serde_json::json!({"adjustments": {"exposure": 0.25}})
        );

        let rewritten = merge_xmp(Some(former), &meta, Some(&recipe)).unwrap();
        assert!(
            !rewritten.contains(FORMER_RT),
            "the former namespace is replaced"
        );
        assert!(!rewritten.contains("retouch:"));
        assert_eq!(rewritten.matches("rawtonic:Flag=").count(), 1);
        assert_eq!(rewritten.matches("<rawtonic:Recipe>").count(), 1);
        assert!(
            rewritten.contains("crs:Exposure2012=\"0.5\""),
            "foreign properties stay"
        );
        assert_eq!(
            read_xmp(&rewritten).unwrap(),
            (meta.clone(), Some(recipe.clone()))
        );
        // Rewriting again leaves exactly one description of ours: the
        // sidecar no longer grows with every save.
        let again = merge_xmp(Some(&rewritten), &meta, Some(&recipe)).unwrap();
        assert_eq!(again, rewritten);
        assert_eq!(again.matches("<rdf:Description").count(), 2);
    }
    #[test]
    fn conflict_and_malformed_input_leave_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.xmp");
        let hash = write_xmp(&p, &Metadata::default(), None, None).unwrap();
        fs::write(&p, "external").unwrap();
        assert!(write_xmp(&p, &Metadata::default(), None, Some(&hash)).is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "external");
        assert!(write_xmp(&p, &Metadata::default(), None, None).is_err());
    }
    /// An IPTC block as Lightroom writes it (attributes, an Alt, the contact
    /// structure as a resource).
    const LIGHTROOM_IPTC: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" xmlns:Iptc4xmpCore="http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/" xmlns:xmpRights="http://ns.adobe.com/xap/1.0/rights/" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
  photoshop:Headline="Summer at the lake" photoshop:City="Ascona" photoshop:Country="Switzerland"
  Iptc4xmpCore:CountryCode="CH" Iptc4xmpCore:Location="Lido" photoshop:Credit="Alex Example" crs:Exposure2012="+0.50">
 <xmpRights:UsageTerms><rdf:Alt><rdf:li xml:lang="x-default">Editorial use only</rdf:li></rdf:Alt></xmpRights:UsageTerms>
 <Iptc4xmpCore:CreatorContactInfo rdf:parseType="Resource"><Iptc4xmpCore:CiEmailWork>n@example.org</Iptc4xmpCore:CiEmailWork><Iptc4xmpCore:CiAdrCity>Zürich</Iptc4xmpCore:CiAdrCity></Iptc4xmpCore:CreatorContactInfo>
</rdf:Description></rdf:RDF></x:xmpmeta>"#;

    #[test]
    fn iptc_core_is_read_from_lightroom_style_xmp() {
        let (meta, _) = read_xmp(LIGHTROOM_IPTC).unwrap();
        let get = |k: &str| meta.iptc.get(k).map(String::as_str);
        assert_eq!(get("headline"), Some("Summer at the lake"));
        assert_eq!(get("city"), Some("Ascona"));
        assert_eq!(get("countryCode"), Some("CH"));
        assert_eq!(get("location"), Some("Lido"));
        assert_eq!(get("usageTerms"), Some("Editorial use only"));
        assert_eq!(get("creatorEmail"), Some("n@example.org"));
        assert_eq!(get("creatorCity"), Some("Zürich"));
        assert_eq!(get("state"), None);
        // Contact fields only count inside the contact structure.
        let stray = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:Iptc4xmpCore="http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/" Iptc4xmpCore:CiEmailWork="x@y"/></rdf:RDF></x:xmpmeta>"#;
        assert!(read_xmp(stray).unwrap().0.iptc.is_empty());
    }

    #[test]
    fn merging_replaces_set_iptc_fields_and_keeps_the_others() {
        let mut meta = read_xmp(LIGHTROOM_IPTC).unwrap().0;
        meta.iptc.clear();
        meta.set_iptc("city", "Locarno");
        meta.set_iptc("state", "Ticino");
        let merged = merge_xmp(Some(LIGHTROOM_IPTC), &meta, None).unwrap();
        let (back, _) = read_xmp(&merged).unwrap();
        let get = |k: &str| back.iptc.get(k).map(String::as_str);
        assert_eq!(get("city"), Some("Locarno"), "replaced");
        assert_eq!(get("state"), Some("Ticino"), "added");
        assert_eq!(get("headline"), Some("Summer at the lake"), "kept");
        assert_eq!(get("usageTerms"), Some("Editorial use only"), "kept");
        assert_eq!(get("creatorEmail"), Some("n@example.org"), "kept");
        assert!(
            merged.contains("crs:Exposure2012=\"+0.50\""),
            "develop settings kept"
        );
        assert_eq!(merged.matches("<photoshop:City>").count(), 1, "{merged}");
        assert!(
            !merged.contains("photoshop:City=\""),
            "the old attribute went"
        );
        // Setting a contact field rewrites the contact structure.
        meta.set_iptc("creatorPhone", "+41 00");
        let merged = merge_xmp(Some(&merged), &meta, None).unwrap();
        let back = read_xmp(&merged).unwrap().0;
        assert_eq!(
            back.iptc.get("creatorPhone").map(String::as_str),
            Some("+41 00")
        );
        assert_eq!(
            back.iptc.get("creatorEmail").map(String::as_str),
            Some("n@example.org"),
            "kept in the structure"
        );
        assert_eq!(
            merged.matches("<Iptc4xmpCore:CreatorContactInfo").count(),
            1,
            "one structure: {merged}"
        );
    }

    #[test]
    fn exports_carry_iptc_and_leave_photos_without_it_unchanged() {
        let mut meta = Metadata {
            title: "T".into(),
            ..Default::default()
        };
        let plain = export_xmp(&meta, "Rawtonic").unwrap();
        assert!(!plain.contains("photoshop"), "{plain}");
        meta.set_iptc("headline", "H & co");
        meta.set_iptc("creatorUrl", "https://example.org");
        let packet = export_xmp(&meta, "Rawtonic").unwrap();
        assert!(packet.contains("<photoshop:Headline>H &amp; co</photoshop:Headline>"));
        let back = read_xmp(&packet).unwrap().0;
        assert_eq!(
            back.iptc.get("creatorUrl").map(String::as_str),
            Some("https://example.org")
        );
        let mut bad = Metadata::default();
        bad.iptc.insert("nonsense".into(), "x".into());
        assert!(bad.validate().is_err());
    }
}
