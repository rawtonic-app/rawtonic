//! Corrected capture times (Shift Capture Time): a camera clock set wrong
//! is corrected by one signed shift of the selected photographs, so a
//! multi-camera job sorts, finds, names and exports in shooting order.
//!
//! The correction is the library's own record (`capture_overrides`, schema
//! 19), kept apart from what the file says (`assets.capture_time`, which the
//! facts pass may write again): rereading a file never undoes a correction,
//! and removing it (Reset) gives back the file's time. No file is read or
//! written here; camera files and their file times are never changed.
//!
//! Arithmetic is exact: a time is the camera's local wall time with whole
//! seconds, the fraction digits it wrote (EXIF SubSecTimeOriginal) and its
//! UTC offset (EXIF OffsetTimeOriginal). A shift moves the wall time by
//! calendar arithmetic (no time zone or daylight-saving conversion), keeps
//! every fraction digit and the offset as written, and invents none.
//!
//! The correction leaves Rawtonic in the photograph's XMP sidecar, as
//! Lightroom's Edit Capture Time does: `exif:DateTimeOriginal` and
//! `photoshop:DateCreated` (`capture_write`, written by the sidecar writer
//! with the library's other metadata), removed again on reset; the value
//! the sidecar holds of the library's is `metadata.xmp_capture` (schema
//! 27). A sidecar whose `exif:DateTimeOriginal` differs from the file's
//! time (another editor's correction) becomes the library's correction
//! when it is read (`adopt_sidecar`).
use crate::CatalogError;
use crate::Library;
use crate::error::bail;
use anyhow::Result;
use jiff::SignedDuration;
use jiff::civil::DateTime;
use rawtonic_metadata::{CaptureWrite, XmpDateTime};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// The effective capture time of asset `a` in SQL: its correction, else
/// what its file says (search, value lists).
pub(crate) const EFFECTIVE: &str =
    "coalesce((SELECT o.captured FROM capture_overrides o WHERE o.asset_id=a.id), a.capture_time)";

/// The form of `local` (and of `assets.capture_time`).
const LOCAL_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const NANOS: i128 = 1_000_000_000;
/// The most fraction digits kept (nanoseconds).
const MAX_DIGITS: usize = 9;

/// A capture time as a camera writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureTime {
    /// Local wall time, whole seconds, `YYYY-MM-DD HH:MM:SS`.
    pub local: String,
    /// Fraction of the second as written, digits only (`"05"` is 50 ms).
    #[serde(default)]
    pub subsec: Option<String>,
    /// UTC offset as written (`+02:00`); never derived.
    #[serde(default)]
    pub offset: Option<String>,
}

/// Why a time or shift cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimeError {
    /// Not a date and time (or an impossible one: 30 February).
    Invalid,
    /// Fraction digits other than 0–9, or more than nine.
    Fraction,
    /// The result would leave the years 0001–9999 EXIF can hold.
    OutOfRange,
}

impl std::fmt::Display for TimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            TimeError::Invalid => "not a valid date and time",
            TimeError::Fraction => "fraction of a second must be at most nine digits",
            TimeError::OutOfRange => "outside the years 0001 to 9999",
        })
    }
}

impl std::error::Error for TimeError {}

/// Digits of a fraction as written: trimmed, 1–9 ASCII digits; empty is none.
fn fraction(text: &str) -> Result<Option<String>, TimeError> {
    let digits = text.trim().trim_end_matches('\0').trim();
    if digits.is_empty() {
        return Ok(None);
    }
    if digits.len() > MAX_DIGITS || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TimeError::Fraction);
    }
    Ok(Some(digits.to_string()))
}

/// Nanoseconds of fraction `digits`.
fn fraction_nanos(digits: &str) -> i128 {
    let value: i128 = digits.parse().unwrap_or(0);
    value * 10i128.pow((MAX_DIGITS - digits.len()) as u32)
}

fn parse_local(text: &str) -> Result<DateTime, TimeError> {
    let text = text.trim();
    for format in [LOCAL_FORMAT, "%Y:%m:%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(time) = DateTime::strptime(format, text) {
            return Ok(time);
        }
    }
    Err(TimeError::Invalid)
}

fn in_range(time: &DateTime) -> bool {
    (1..=9999).contains(&time.year())
}

/// Seconds since 0001-01-01 00:00:00 (proleptic Gregorian, no time zone).
fn epoch() -> DateTime {
    jiff::civil::date(1, 1, 1).at(0, 0, 0, 0)
}

/// The wall time `seconds` after 0001-01-01 00:00:00, by whole days and
/// the time of day (jiff adds a duration to a civil time in nanoseconds,
/// which spans only about 292 years).
fn from_epoch(seconds: i64) -> Option<DateTime> {
    let days = seconds.div_euclid(86_400);
    let of_day = SignedDuration::from_secs(seconds.rem_euclid(86_400));
    epoch()
        .date()
        .checked_add(jiff::Span::new().try_days(days).ok()?)
        .ok()?
        .to_datetime(jiff::civil::Time::midnight())
        .checked_add(of_day)
        .ok()
}

impl CaptureTime {
    /// A time from a camera's fields: `local` in EXIF (`2026:10:30 14:05:09`)
    /// or library form, `subsec` and `offset` as written (empty: absent).
    pub fn new(local: &str, subsec: Option<&str>, offset: Option<&str>) -> Result<Self, TimeError> {
        let time = parse_local(local)?;
        ensure_range(&time)?;
        Ok(Self {
            local: time.strftime(LOCAL_FORMAT).to_string(),
            subsec: subsec.map(fraction).transpose()?.flatten(),
            offset: offset
                .map(|o| o.trim().trim_end_matches('\0').trim().to_string())
                .filter(|o| !o.is_empty()),
        })
    }

    /// This time checked: what `new` accepts, in its normal form.
    pub fn validated(&self) -> Result<Self, TimeError> {
        Self::new(&self.local, self.subsec.as_deref(), self.offset.as_deref())
    }

    fn wall(&self) -> Result<DateTime, TimeError> {
        parse_local(&self.local)
    }

    /// Nanoseconds since 0001-01-01 (wall time), for exact differences.
    fn nanos(&self) -> Result<i128, TimeError> {
        let seconds = self.wall()?.duration_since(epoch()).as_secs() as i128;
        Ok(seconds * NANOS + self.subsec.as_deref().map_or(0, fraction_nanos))
    }

    /// This time moved by `shift`: the wall time by calendar arithmetic, the
    /// fraction with as many digits as it or the shift has (none when
    /// neither has one), the offset as it was.
    pub fn shifted(&self, shift: &Shift) -> Result<Self, TimeError> {
        let own = self.subsec.as_deref().map_or(0, str::len);
        let digits = own.max(shift.digits);
        let total = self.nanos()? + shift.nanos;
        let seconds = total.div_euclid(NANOS);
        let nanos = total.rem_euclid(NANOS);
        let seconds = i64::try_from(seconds).map_err(|_| TimeError::OutOfRange)?;
        let wall = from_epoch(seconds).ok_or(TimeError::OutOfRange)?;
        ensure_range(&wall)?;
        let subsec = (digits > 0).then(|| {
            let scaled = nanos / 10i128.pow((MAX_DIGITS - digits) as u32);
            format!("{scaled:0digits$}")
        });
        Ok(Self {
            local: wall.strftime(LOCAL_FORMAT).to_string(),
            subsec,
            offset: self.offset.clone(),
        })
    }

    /// The shift that moves this time to `corrected` (wall time, with an
    /// optional fraction). Without a fraction the corrected time keeps this
    /// one's: setting the clock to the second does not move the shots
    /// within it.
    pub fn shift_to(&self, corrected: &str) -> Result<Shift, TimeError> {
        let (whole, fraction_text) = match corrected.trim().split_once('.') {
            Some((whole, digits)) => (whole, Some(digits)),
            None => (corrected.trim(), None),
        };
        // The date and time first: "30.10.2026" is no date, not a bad fraction.
        CaptureTime::new(whole, None, None)?;
        let target_fraction = match fraction_text {
            Some(digits) => Some(fraction(digits)?.ok_or(TimeError::Fraction)?),
            None => self.subsec.clone(),
        };
        let target = CaptureTime::new(whole, target_fraction.as_deref(), None)?;
        let nanos = target.nanos()? - self.nanos()?;
        // Exact to the finer of the two: .345 → .5 is +.155, not +.2.
        let digits = target_fraction
            .as_deref()
            .map_or(0, str::len)
            .max(self.subsec.as_deref().map_or(0, str::len));
        Ok(Shift::exact(nanos, digits))
    }

    /// This time as XMP writes it. An offset XMP cannot hold (not
    /// `±HH:MM`) is left out rather than written malformed.
    pub fn to_xmp(&self) -> XmpDateTime {
        let (date, clock) = self
            .local
            .split_once(' ')
            .unwrap_or((self.local.as_str(), "00:00:00"));
        let mut value = XmpDateTime {
            date: date.to_string(),
            time: clock.to_string(),
            fraction: self.subsec.clone(),
            offset: self.offset.clone(),
        };
        if XmpDateTime::parse(&value.to_xmp()).as_ref() != Some(&value) {
            value.offset = None;
        }
        value
    }

    /// A time from its XMP form.
    pub fn from_xmp(value: &XmpDateTime) -> Result<Self, TimeError> {
        Self::new(
            &format!("{} {}", value.date, value.time),
            value.fraction.as_deref(),
            value.utc_offset(),
        )
    }

    /// The fields of a photograph's EXIF map (`exif` of its editor state)
    /// this time sets: `DateTimeOriginal` in the map's form, and
    /// `SubSecTimeOriginal`/`OffsetTimeOriginal` (`None`: removed).
    pub fn exif_fields(&self) -> [(&'static str, Option<String>); 3] {
        [
            ("DateTimeOriginal", Some(self.local.clone())),
            ("SubSecTimeOriginal", self.subsec.clone()),
            ("OffsetTimeOriginal", self.offset.clone()),
        ]
    }
}

fn ensure_range(time: &DateTime) -> Result<(), TimeError> {
    if in_range(time) {
        Ok(())
    } else {
        Err(TimeError::OutOfRange)
    }
}

/// A signed shift, exact to the nanosecond, with the number of fraction
/// digits it was given with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shift {
    /// Signed nanoseconds (as a string in JSON: beyond JavaScript's exact
    /// integers).
    #[serde(with = "nanos_text")]
    pub nanos: i128,
    /// Fraction digits it carries (0–9).
    pub digits: usize,
}

mod nanos_text {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(value: &i128, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i128, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// The parts of a shift as a person enters them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShiftParts {
    /// Earlier instead of later.
    pub negative: bool,
    pub days: String,
    pub hours: String,
    pub minutes: String,
    /// Seconds, with an optional fraction (`.` or `,`).
    pub seconds: String,
}

/// Which part of a shift cannot be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShiftField {
    Days,
    Hours,
    Minutes,
    Seconds,
}

/// More than any EXIF year range: keeps `nanos` far from overflow.
const MOST_DAYS: i128 = 3_660_000;

impl Shift {
    fn exact(nanos: i128, digits: usize) -> Self {
        // Fewest digits that still hold the shift exactly.
        let mut digits = digits.min(MAX_DIGITS);
        while digits > 0 && nanos % 10i128.pow((MAX_DIGITS - digits + 1) as u32) == 0 {
            digits -= 1;
        }
        Self { nanos, digits }
    }

    /// A shift from its parts: whole non-negative days, hours, minutes and
    /// seconds (any size: 90 minutes is fine), the seconds with up to nine
    /// fraction digits; empty parts are zero.
    pub fn from_parts(parts: &ShiftParts) -> Result<Self, ShiftField> {
        let whole = |text: &str, field| -> Result<i128, ShiftField> {
            let text = text.trim();
            if text.is_empty() {
                return Ok(0);
            }
            if text.len() > 9 || !text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(field);
            }
            text.parse().map_err(|_| field)
        };
        let days = whole(&parts.days, ShiftField::Days)?;
        let hours = whole(&parts.hours, ShiftField::Hours)?;
        let minutes = whole(&parts.minutes, ShiftField::Minutes)?;
        let seconds_text = parts.seconds.trim().replace(',', ".");
        let (seconds, digits) = match seconds_text.split_once('.') {
            Some((whole_part, fraction_part)) => {
                let digits = fraction(fraction_part)
                    .map_err(|_| ShiftField::Seconds)?
                    .ok_or(ShiftField::Seconds)?;
                (
                    whole(whole_part, ShiftField::Seconds)? * NANOS + fraction_nanos(&digits),
                    digits.len(),
                )
            }
            None => (whole(&seconds_text, ShiftField::Seconds)? * NANOS, 0),
        };
        let nanos = ((days * 24 + hours) * 60 + minutes) * 60 * NANOS + seconds;
        if nanos > MOST_DAYS * 86_400 * NANOS {
            return Err(if days > 0 {
                ShiftField::Days
            } else {
                ShiftField::Hours
            });
        }
        Ok(Self::exact(
            if parts.negative { -nanos } else { nanos },
            digits,
        ))
    }

    /// The parts of this shift (largest units first, days unbounded).
    pub fn parts(&self) -> ShiftParts {
        let magnitude = self.nanos.abs();
        let seconds = magnitude / NANOS;
        let fraction = magnitude % NANOS;
        let mut seconds_text = (seconds % 60).to_string();
        if self.digits > 0 {
            let scaled = fraction / 10i128.pow((MAX_DIGITS - self.digits) as u32);
            seconds_text = format!("{seconds_text}.{scaled:0width$}", width = self.digits);
        }
        ShiftParts {
            negative: self.nanos < 0,
            days: (seconds / 86_400).to_string(),
            hours: (seconds / 3600 % 24).to_string(),
            minutes: (seconds / 60 % 60).to_string(),
            seconds: seconds_text,
        }
    }

    pub fn is_zero(&self) -> bool {
        self.nanos == 0
    }
}

/// One photograph's correction to write: from `expected` (its correction
/// when the change was planned; `None`: it had none) to `new` (`None`:
/// removed, its file's time again).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureChange {
    pub asset_id: String,
    pub expected: Option<CaptureTime>,
    pub new: Option<CaptureTime>,
}

/// Sets `time`'s fields in an editor state's EXIF map, if it has one.
pub fn overlay(state: &mut Value, time: &CaptureTime) {
    let Some(exif) = state.get_mut("exif").and_then(Value::as_object_mut) else {
        return;
    };
    for (key, value) in time.exif_fields() {
        match value {
            Some(value) => {
                exif.insert(key.into(), Value::String(value));
            }
            None => {
                exif.remove(key);
            }
        }
    }
}

/// Asset `id`'s corrected capture time, if it has one.
pub(crate) fn override_of(conn: &Connection, id: &str) -> Result<Option<CaptureTime>> {
    Ok(conn
        .query_row(
            "SELECT captured,subsec,offset FROM capture_overrides WHERE asset_id=?",
            [id],
            |r| {
                Ok(CaptureTime {
                    local: r.get(0)?,
                    subsec: r.get(1)?,
                    offset: r.get(2)?,
                })
            },
        )
        .optional()?)
}

/// What the next write of asset `id`'s XMP sidecar does with its corrected
/// capture time, and the value of the library's the sidecar holds after it
/// (`metadata.xmp_capture`): a correction is written; one reset removes
/// the value the library put there or took from there; otherwise the
/// sidecar's dates stay as they are.
pub(crate) fn capture_write(conn: &Connection, id: &str) -> Result<(CaptureWrite, Option<String>)> {
    if let Some(time) = override_of(conn, id)? {
        let value = time.to_xmp();
        let text = value.to_xmp();
        return Ok((CaptureWrite::Set(value), Some(text)));
    }
    let owned: Option<String> = conn
        .query_row(
            "SELECT xmp_capture FROM metadata WHERE asset_id=?",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(match owned.as_deref().and_then(XmpDateTime::parse) {
        Some(value) => (CaptureWrite::Remove(value), None),
        None => (CaptureWrite::Keep, None),
    })
}

/// Takes the capture time an XMP sidecar the library reads states
/// (`stated`, its `exif:DateTimeOriginal`) as asset `id`'s correction: a
/// time other than the file's (Lightroom's Edit Capture Time, or Rawtonic's
/// own in a sidecar written by another library) becomes the correction,
/// replacing the library's; the file's own time removes the library's
/// correction (the sidecar is what the library takes); for a file read that
/// states no time any sidecar time is a correction. A sidecar without
/// one leaves the correction as it is, and so does a photograph whose
/// file was not read yet: the facts pass takes it then
/// (`Library::adopt_sidecar_on_disk`). Only the catalog is written.
pub(crate) fn adopt_sidecar(
    conn: &Connection,
    id: &str,
    stated: Option<&XmpDateTime>,
) -> Result<()> {
    let Some(stated) = stated else {
        return Ok(());
    };
    let Ok(time) = CaptureTime::from_xmp(stated) else {
        return Ok(());
    };
    // The file's time with the fraction and offset it states (none known
    // for photographs whose facts were read before schema 28: whole
    // seconds then), and whether the file was read at all.
    let row: Option<(bool, Option<CaptureTime>)> = conn
        .query_row(
            "SELECT facts_read IN (1,2),capture_time,capture_subsec,capture_offset FROM assets WHERE id=?",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, Option<String>>(1)?.map(|local| CaptureTime {
                        local,
                        subsec: r.get(2).ok().flatten(),
                        offset: r.get(3).ok().flatten(),
                    }),
                ))
            },
        )
        .optional()?;
    let Some((read, camera)) = row else {
        return Ok(());
    };
    let camera = camera.filter(|c| !c.local.is_empty());
    // Not read yet: the facts pass compares it then. A file read that
    // states no time (a date-less scan) has nothing the sidecar's could
    // equal: its time is the correction (G72).
    if camera.is_none() && !read {
        return Ok(());
    }
    let current = override_of(conn, id)?.map(|c| c.to_xmp());
    if current.as_ref().is_some_and(|c| states_no_more(c, stated)) {
        // The library's own correction, as it wrote it (or with less: a
        // field another editor left out stays the library's).
        conn.execute(
            "UPDATE metadata SET xmp_capture=? WHERE asset_id=?",
            params![stated.to_xmp(), id],
        )?;
    } else if !current.as_ref().is_some_and(|c| c.same_moment(stated))
        && camera
            .as_ref()
            .is_some_and(|camera| stated.same_moment(&camera.to_xmp()))
    {
        // The file's time: no correction (equal times create none). The
        // library's correction with a field added (below) is no file
        // time, even where the file leaves that field out.
        conn.execute("DELETE FROM capture_overrides WHERE asset_id=?", [id])?;
        conn.execute(
            "UPDATE metadata SET xmp_capture=NULL WHERE asset_id=?",
            [id],
        )?;
    } else {
        conn.execute(
            "INSERT INTO capture_overrides(asset_id,captured,subsec,offset) VALUES(?,?,?,?)
             ON CONFLICT(asset_id) DO UPDATE SET captured=excluded.captured,
                subsec=excluded.subsec,offset=excluded.offset",
            params![id, time.local, time.subsec, time.offset],
        )?;
        conn.execute(
            "UPDATE metadata SET xmp_capture=? WHERE asset_id=?",
            params![stated.to_xmp(), id],
        )?;
    }
    Ok(())
}

/// Whether `stated` is the moment `current` is and states no fraction or
/// UTC offset `current` leaves out: a sidecar that adds one is a new
/// correction, so the field the photographer chose there is kept.
/// (A fraction of zeros is a field stated too: `.000` says the time was
/// kept to the millisecond.)
fn states_no_more(current: &XmpDateTime, stated: &XmpDateTime) -> bool {
    current.same_moment(stated)
        && (stated.fraction.is_none() || current.fraction.is_some())
        && (stated.utc_offset().is_none() || current.utc_offset().is_some())
}

/// Applies a deferred catalog wall time inside the caller's transaction.
/// The camera facts stay untouched; imported values never replace a correction.
pub(crate) fn apply_imported_capture_time(conn: &Connection, id: &str) -> Result<()> {
    let pending: Option<String> = conn
        .query_row(
            "SELECT wall_time FROM pending_capture_times WHERE asset_id=?",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(pending) = pending else {
        return Ok(());
    };
    if override_of(conn, id)?.is_some() {
        conn.execute("DELETE FROM pending_capture_times WHERE asset_id=?", [id])?;
        return Ok(());
    }
    // A photograph whose file was never read has nothing to compare yet:
    // the import stays waiting, a camera time may still appear later.
    let facts_read: Option<bool> = conn
        .query_row(
            "SELECT facts_read IN (1,2) FROM assets WHERE id=?",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(comparable) = facts_read else {
        return Ok(());
    };
    if !comparable {
        return Ok(());
    }
    // A file that states no capture time at all (a date-less scan) has
    // nothing to compare with, so the imported Capture One time becomes the
    // correction itself, without a UTC offset: the photographer set that
    // date on purpose and no file value must override it (G72, coordinator
    // 2026-12-01).
    let camera: Option<(String, Option<String>, Option<String>)> = conn.query_row(
        "SELECT capture_time,capture_subsec,capture_offset FROM assets WHERE id=? AND capture_time IS NOT NULL AND capture_time<>''",
        [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional()?;
    let Some((local, subsec, offset)) = camera else {
        let value = XmpDateTime::parse(&pending)
            .ok_or_else(|| anyhow::anyhow!("Invalid imported capture time"))?;
        let corrected = CaptureTime::from_xmp(&value)?;
        conn.execute(
            "INSERT INTO capture_overrides(asset_id,captured,subsec,offset) VALUES(?,?,?,?)",
            params![id, corrected.local, corrected.subsec, corrected.offset],
        )?;
        conn.execute(
            "UPDATE metadata SET xmp_status='pending' WHERE asset_id=? AND xmp_status='synced'",
            [id],
        )?;
        conn.execute("DELETE FROM pending_capture_times WHERE asset_id=?", [id])?;
        return Ok(());
    };
    // A camera time this library cannot compare with (the facts' own check
    // takes year 0000, `CaptureTime` only 0001-9999) leaves the import
    // waiting like unknown facts: an error here would fail the facts pass
    // of the whole library, every time it meets this photograph.
    let Ok(camera) = CaptureTime::new(&local, subsec.as_deref(), offset.as_deref()) else {
        return Ok(());
    };
    let mut value = XmpDateTime::parse(&pending)
        .ok_or_else(|| anyhow::anyhow!("Invalid imported capture time"))?;
    value.offset = camera.to_xmp().offset;
    let corrected = CaptureTime::from_xmp(&value)?;
    let fraction = |time: &CaptureTime| {
        time.subsec
            .as_deref()
            .unwrap_or("")
            .trim_end_matches('0')
            .to_owned()
    };
    if camera.local != corrected.local || fraction(&camera) != fraction(&corrected) {
        conn.execute(
            "INSERT INTO capture_overrides(asset_id,captured,subsec,offset) VALUES(?,?,?,?)",
            params![id, corrected.local, corrected.subsec, corrected.offset],
        )?;
        conn.execute(
            "UPDATE metadata SET xmp_status='pending' WHERE asset_id=? AND xmp_status='synced'",
            [id],
        )?;
    }
    conn.execute("DELETE FROM pending_capture_times WHERE asset_id=?", [id])?;
    Ok(())
}

/// Drops the library's IPTC Date Created of asset `id` when it holds the
/// correction being replaced or removed (`removed`): read from a sidecar
/// the correction came from (Lightroom writes it beside its edited capture
/// time) or from one the library wrote, it is that correction, not a date
/// of its own; while a correction is set it owns `photoshop:DateCreated`,
/// and a reset removes it. An IPTC Date Created of another value stays.
fn forget_mirrored_date(conn: &Connection, id: &str, removed: &CaptureTime) -> Result<()> {
    let data: Option<String> = conn
        .query_row("SELECT data FROM metadata WHERE asset_id=?", [id], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(data) = data else {
        return Ok(());
    };
    let mut metadata: rawtonic_metadata::Metadata = serde_json::from_str(&data)?;
    let mirrored = metadata
        .iptc
        .get("dateCreated")
        .and_then(|value| XmpDateTime::parse(value))
        .is_some_and(|value| value.same_moment(&removed.to_xmp()));
    if mirrored {
        metadata.iptc.remove("dateCreated");
        conn.execute(
            "UPDATE metadata SET data=? WHERE asset_id=?",
            params![serde_json::to_string(&metadata)?, id],
        )?;
        conn.execute(
            "UPDATE assets SET search_text=? WHERE id=?",
            params![crate::search_text(&metadata), id],
        )?;
    }
    Ok(())
}

impl Library {
    /// Takes a foreign catalog's local capture time, keeping the camera's
    /// offset for a real shift. Equal wall times are not corrections. Unknown
    /// facts defer the comparison durably; an existing correction always wins.
    pub fn import_wall_capture_time(
        &self,
        id: &str,
        value: &XmpDateTime,
    ) -> Result<(), CatalogError> {
        self.import_wall_capture_time_with_facts(id, value, None)
    }

    /// `import_wall_capture_time` together with the `facts` just read from
    /// the photograph's file (`record_facts`), in one transaction: this
    /// import waits before the facts are compared, so a value an earlier
    /// import left waiting (a date-less scan imported by an older version)
    /// never becomes the correction in its place. A correction the
    /// photograph has still wins over both.
    pub fn import_wall_capture_time_with_facts(
        &self,
        id: &str,
        value: &XmpDateTime,
        facts: Option<&crate::CaptureFacts>,
    ) -> Result<(), CatalogError> {
        let mut value = value.clone();
        value.offset = None;
        CaptureTime::from_xmp(&value)?;
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO pending_capture_times(asset_id,wall_time) VALUES(?,?)
             ON CONFLICT(asset_id) DO UPDATE SET wall_time=excluded.wall_time",
            params![id, value.to_xmp()],
        )?;
        if let Some(facts) = facts {
            self.write_facts_in(&tx, id, facts)?;
        }
        apply_imported_capture_time(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Asset `id`'s corrected capture time, if it has one.
    pub fn capture_override(&self, id: &str) -> Result<Option<CaptureTime>, CatalogError> {
        Ok(override_of(&self.conn, id)?)
    }

    /// `adopt_sidecar` for a photograph whose file's time was just read for
    /// the first time (the facts pass), from the XMP sidecar the library
    /// adopted when it was added: read again only while it is that same
    /// sidecar (its digest), and never over a correction the photograph
    /// has. Anything unreadable is left for an explicit read (Use XMP).
    pub(crate) fn adopt_sidecar_on_disk(
        &self,
        conn: &Connection,
        id: &str,
        photo: &std::path::Path,
    ) -> Result<()> {
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT xmp_hash,xmp_capture FROM metadata WHERE asset_id=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((Some(hash), None)) = row else {
            return Ok(());
        };
        if override_of(conn, id)?.is_some() {
            return Ok(());
        }
        let Some(sidecar) = rawtonic_metadata::existing_sidecar(photo) else {
            return Ok(());
        };
        let Ok(bytes) = rawtonic_metadata::read_xmp_bytes(&sidecar) else {
            return Ok(());
        };
        if rawtonic_fs::sha256_hex(&bytes) != hash {
            return Ok(());
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return Ok(());
        };
        let stated = rawtonic_metadata::read_capture_time(text).unwrap_or_default();
        adopt_sidecar(conn, id, stated.as_ref())
    }

    /// The corrected capture times of those of `ids` that have one.
    pub fn capture_overrides(
        &self,
        ids: &[String],
    ) -> Result<HashMap<String, CaptureTime>, CatalogError> {
        let mut query = self.conn.prepare_cached(
            "SELECT captured,subsec,offset FROM capture_overrides WHERE asset_id=?",
        )?;
        let mut found = HashMap::new();
        for id in ids {
            let time = query
                .query_row([id], |r| {
                    Ok(CaptureTime {
                        local: r.get(0)?,
                        subsec: r.get(1)?,
                        offset: r.get(2)?,
                    })
                })
                .optional()?;
            if let Some(time) = time {
                found.insert(id.clone(), time);
            }
        }
        Ok(found)
    }

    /// Writes `changes` in one transaction, all or none: when any
    /// photograph is gone or its correction is no longer the one expected
    /// (changed since the change was planned), nothing is written and those
    /// photographs are returned. Returns no conflicts once written.
    pub fn set_capture_times(
        &self,
        changes: &[CaptureChange],
    ) -> Result<Vec<String>, CatalogError> {
        let mut checked = Vec::with_capacity(changes.len());
        for change in changes {
            let new = match &change.new {
                Some(time) => Some(time.validated()?),
                None => None,
            };
            checked.push((change, new));
        }
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let mut conflicts = Vec::new();
        for (change, _) in &checked {
            let exists: bool = tx
                .query_row(
                    "SELECT 1 FROM assets WHERE id=?",
                    [&change.asset_id],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false);
            let current = self.capture_override(&change.asset_id)?;
            if !exists || current != change.expected {
                conflicts.push(change.asset_id.clone());
            }
        }
        if !conflicts.is_empty() {
            return Ok(conflicts);
        }
        for (change, new) in checked {
            // An explicit correction/reset supersedes a deferred import too.
            tx.execute(
                "DELETE FROM pending_capture_times WHERE asset_id=?",
                [&change.asset_id],
            )?;
            // The correction being replaced or removed: an IPTC Date
            // Created mirroring it is no date of its own.
            if let Some(replaced) = &change.expected {
                forget_mirrored_date(&tx, &change.asset_id, replaced)?;
            }
            match new {
                Some(time) => tx.execute(
                    "INSERT INTO capture_overrides(asset_id,captured,subsec,offset) VALUES(?,?,?,?)
                     ON CONFLICT(asset_id) DO UPDATE SET captured=excluded.captured,
                        subsec=excluded.subsec,offset=excluded.offset",
                    params![change.asset_id, time.local, time.subsec, time.offset],
                )?,
                None => tx.execute(
                    "DELETE FROM capture_overrides WHERE asset_id=?",
                    [&change.asset_id],
                )?,
            };
            // The XMP sidecar follows (`capture_write`); one changed
            // elsewhere stays a conflict.
            tx.execute(
                "UPDATE metadata SET xmp_status='pending' WHERE asset_id=? AND xmp_status='synced'",
                [&change.asset_id],
            )?;
        }
        tx.commit()?;
        Ok(Vec::new())
    }
}

/// A `CaptureTime` from its parts (tests and callers that build one).
pub fn time(
    local: &str,
    subsec: Option<&str>,
    offset: Option<&str>,
) -> Result<CaptureTime, CatalogError> {
    match CaptureTime::new(local, subsec, offset) {
        Ok(time) => Ok(time),
        Err(e) => bail!("{local:?}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(local: &str, subsec: Option<&str>) -> CaptureTime {
        CaptureTime::new(local, subsec, Some("+02:00")).unwrap()
    }

    fn parts(negative: bool, d: &str, h: &str, m: &str, s: &str) -> ShiftParts {
        ShiftParts {
            negative,
            days: d.into(),
            hours: h.into(),
            minutes: m.into(),
            seconds: s.into(),
        }
    }

    fn shift(negative: bool, d: &str, h: &str, m: &str, s: &str) -> Shift {
        Shift::from_parts(&parts(negative, d, h, m, s)).unwrap()
    }

    #[test]
    fn a_shift_keeps_fraction_digits_and_offset() {
        let t = at("2026:10:30 23:59:59", Some("050"));
        let moved = t.shifted(&shift(false, "", "", "", "1")).unwrap();
        assert_eq!(moved.local, "2026-10-31 00:00:00");
        assert_eq!(moved.subsec.as_deref(), Some("050"));
        assert_eq!(moved.offset.as_deref(), Some("+02:00"));
        // And back exactly.
        assert_eq!(moved.shifted(&shift(true, "", "", "", "1")).unwrap(), t);
    }

    #[test]
    fn a_fractional_shift_adds_only_the_digits_it_needs() {
        let t = at("2026-10-30 12:00:00", Some("5"));
        let moved = t.shifted(&shift(false, "", "", "", "0.75")).unwrap();
        assert_eq!(moved.local, "2026-10-30 12:00:01");
        assert_eq!(moved.subsec.as_deref(), Some("25"));
        // A time without a fraction gains none from a whole shift...
        let plain = CaptureTime::new("2026-10-30 12:00:00", None, None).unwrap();
        let moved = plain.shifted(&shift(false, "", "1", "", "")).unwrap();
        assert_eq!(moved.subsec, None);
        assert_eq!(moved.offset, None);
        // ...and only the shift's own digits from a fractional one.
        let moved = plain.shifted(&shift(true, "", "", "", "0.5")).unwrap();
        assert_eq!(moved.local, "2026-10-30 11:59:59");
        assert_eq!(moved.subsec.as_deref(), Some("5"));
    }

    #[test]
    fn calendar_boundaries_are_plain_arithmetic() {
        let leap = at("2024-02-28 23:30:00", None);
        assert_eq!(
            leap.shifted(&shift(false, "", "1", "", "")).unwrap().local,
            "2024-02-29 00:30:00"
        );
        assert_eq!(
            leap.shifted(&shift(false, "1", "1", "", "")).unwrap().local,
            "2024-03-01 00:30:00"
        );
        let new_year = at("2025-12-31 23:00:00", Some("999"));
        let moved = new_year.shifted(&shift(false, "", "", "60", "")).unwrap();
        assert_eq!(
            (moved.local.as_str(), moved.subsec.as_deref()),
            ("2026-01-01 00:00:00", Some("999"))
        );
        // A daylight-saving night is not special: wall time moves by the shift.
        let dst = at("2026-03-29 01:59:59", None);
        assert_eq!(
            dst.shifted(&shift(false, "", "", "", "1")).unwrap().local,
            "2026-03-29 02:00:00"
        );
        assert_eq!(
            at("2026-03-01 00:00:00", None)
                .shifted(&shift(true, "1", "", "", ""))
                .unwrap()
                .local,
            "2026-02-28 00:00:00"
        );
    }

    #[test]
    fn relative_intervals_survive_any_shift() {
        let burst = [
            at("2026-10-30 12:00:00", Some("01")),
            at("2026-10-30 12:00:00", Some("34")),
            at("2026-10-30 12:00:01", Some("02")),
        ];
        for s in [
            shift(false, "", "", "", "0.99"),
            shift(true, "400", "23", "59", "59.999999999"),
            shift(false, "", "", "", "3601.5"),
        ] {
            let moved: Vec<_> = burst.iter().map(|t| t.shifted(&s).unwrap()).collect();
            for i in 1..burst.len() {
                assert_eq!(
                    moved[i].nanos().unwrap() - moved[i - 1].nanos().unwrap(),
                    burst[i].nanos().unwrap() - burst[i - 1].nanos().unwrap()
                );
            }
        }
    }

    proptest::proptest! {
        /// Any shift and its opposite give back the exact time, and any two
        /// shots keep their exact interval.
        #[test]
        fn shifts_are_exact_and_reversible(
            seconds_a in 0i64..(3000 * 365 * 86_400),
            seconds_b in 0i64..(3000 * 365 * 86_400),
            fraction_a in proptest::option::of("[0-9]{1,6}"),
            fraction_b in proptest::option::of("[0-9]{1,3}"),
            shift_nanos in -(500i128 * 365 * 86_400 * NANOS)..(500i128 * 365 * 86_400 * NANOS),
            digits in 0usize..=9,
        ) {
            let base = jiff::civil::date(1000, 1, 1).at(0, 0, 0, 0).duration_since(epoch()).as_secs();
            let at = |seconds: i64, fraction: &Option<String>| CaptureTime::new(
                &from_epoch(base + seconds).unwrap().strftime(LOCAL_FORMAT).to_string(),
                fraction.as_deref(),
                Some("-03:30"),
            ).unwrap();
            let (a, b) = (at(seconds_a, &fraction_a), at(seconds_b, &fraction_b));
            let unit = 10i128.pow((MAX_DIGITS - digits) as u32);
            let shift = Shift::exact(shift_nanos / unit * unit, digits);
            let back = Shift { nanos: -shift.nanos, digits: shift.digits };
            let (moved_a, moved_b) = (a.shifted(&shift).unwrap(), b.shifted(&shift).unwrap());
            proptest::prop_assert_eq!(moved_b.nanos().unwrap() - moved_a.nanos().unwrap(),
                b.nanos().unwrap() - a.nanos().unwrap());
            proptest::prop_assert_eq!(moved_a.nanos().unwrap() - a.nanos().unwrap(), shift.nanos);
            proptest::prop_assert_eq!(moved_a.offset.as_deref(), Some("-03:30"));
            let returned = moved_a.shifted(&back).unwrap();
            proptest::prop_assert_eq!(returned.nanos().unwrap(), a.nanos().unwrap());
            proptest::prop_assert_eq!(returned.local, a.local);
            // Every fraction digit written is kept (padded to the shift's digits at most).
            if let Some(fraction) = &a.subsec {
                let kept = returned.subsec.clone().unwrap();
                proptest::prop_assert!(kept.starts_with(fraction.as_str()));
                proptest::prop_assert!(kept[fraction.len()..].bytes().all(|d| d == b'0'));
            }
        }
    }

    #[test]
    fn results_outside_exif_years_are_refused() {
        let early = at("0001-01-01 00:00:00", None);
        assert_eq!(
            early.shifted(&shift(true, "", "", "", "1")),
            Err(TimeError::OutOfRange)
        );
        let late = at("9999-12-31 23:59:59", Some("9"));
        assert_eq!(
            late.shifted(&shift(false, "", "", "", "0.1")),
            Err(TimeError::OutOfRange)
        );
    }

    #[test]
    fn malformed_parts_name_their_field() {
        for (p, field) in [
            (parts(false, "-1", "", "", ""), ShiftField::Days),
            (parts(false, "", "1.5", "", ""), ShiftField::Hours),
            (parts(false, "", "", "x", ""), ShiftField::Minutes),
            (
                parts(false, "", "", "", "1.1234567891"),
                ShiftField::Seconds,
            ),
            (parts(false, "", "", "", "1."), ShiftField::Seconds),
            (parts(false, "999999999", "", "", ""), ShiftField::Days),
        ] {
            assert_eq!(Shift::from_parts(&p), Err(field), "{p:?}");
        }
        assert!(shift(false, "", "", "", "").is_zero());
        assert_eq!(shift(false, "", "", "", "1,5").nanos, 1_500_000_000);
    }

    #[test]
    fn parts_round_trip() {
        let s = shift(true, "2", "25", "61", "7.250");
        assert_eq!(s.digits, 2);
        assert_eq!(s.parts(), parts(true, "3", "2", "1", "7.25"));
        assert_eq!(Shift::from_parts(&s.parts()).unwrap(), s);
    }

    #[test]
    fn a_reference_correction_gives_the_shift_between() {
        let reference = at("2026-10-30 12:00:00", Some("345"));
        // To the second: the fraction stays.
        let s = reference.shift_to("2026-10-30 13:02:03").unwrap();
        assert_eq!(s.nanos, 3723 * NANOS);
        assert_eq!(s.digits, 0);
        assert_eq!(
            reference.shifted(&s).unwrap().subsec.as_deref(),
            Some("345")
        );
        // With a fraction: exactly that.
        let s = reference.shift_to("2026-10-30 11:59:59.5").unwrap();
        assert_eq!(s.nanos, -845_000_000);
        let moved = reference.shifted(&s).unwrap();
        assert_eq!(
            (moved.local.as_str(), moved.subsec.as_deref()),
            ("2026-10-30 11:59:59", Some("500"))
        );
        assert_eq!(
            reference.shift_to("2026-02-30 00:00:00"),
            Err(TimeError::Invalid)
        );
        // Mixed precision: the shift keeps the reference's digits, and a
        // coarser photo moves by exactly as much.
        let s = reference.shift_to("2026-10-30 12:00:00.5").unwrap();
        assert_eq!((s.nanos, s.digits), (155_000_000, 3));
        let other = at("2026-10-30 12:00:00", Some("1"));
        assert_eq!(other.shifted(&s).unwrap().subsec.as_deref(), Some("255"));
    }

    #[test]
    fn camera_fields_are_read_as_written() {
        let t = CaptureTime::new("2026:10:30 14:05:09", Some(" 07\0"), Some("-05:00 ")).unwrap();
        assert_eq!(t.local, "2026-10-30 14:05:09");
        assert_eq!(t.subsec.as_deref(), Some("07"));
        assert_eq!(t.offset.as_deref(), Some("-05:00"));
        assert_eq!(
            CaptureTime::new("2026:10:30 14:05:09", Some("1x"), None),
            Err(TimeError::Fraction)
        );
        assert_eq!(
            CaptureTime::new("0000:00:00 00:00:00", None, None),
            Err(TimeError::Invalid)
        );
        assert_eq!(
            CaptureTime::new("2026:10:30 14:05:09", Some(""), Some(""))
                .unwrap()
                .subsec,
            None
        );
    }

    /// Every spelling a capture time is stored or written in is read, in
    /// one normal form, and what is not a time is refused with its reason
    /// (pinned before the date library changed, DEPC1).
    #[test]
    fn stored_spellings_are_read_in_one_form() {
        for (text, expected) in [
            ("2026-10-30 14:05:09", Ok("2026-10-30 14:05:09")),
            ("2026:10:30 14:05:09", Ok("2026-10-30 14:05:09")),
            ("2026-10-30T14:05:09", Ok("2026-10-30 14:05:09")),
            ("  2026-10-30 14:05:09\t", Ok("2026-10-30 14:05:09")),
            ("2026-1-3 4:5:9", Ok("2026-01-03 04:05:09")),
            ("2024-02-29 00:00:00", Ok("2024-02-29 00:00:00")),
            ("0001-01-01 00:00:00", Ok("0001-01-01 00:00:00")),
            ("9999-12-31 23:59:59", Ok("9999-12-31 23:59:59")),
            ("0000-12-31 23:59:59", Err(TimeError::OutOfRange)),
            ("2023-02-29 00:00:00", Err(TimeError::Invalid)),
            ("2026-10-30 24:00:00", Err(TimeError::Invalid)),
            ("2026-10-30 14:05", Err(TimeError::Invalid)),
            ("2026-10-30 14:05:09.5", Err(TimeError::Invalid)),
            ("2026-10-30 14:05:09+02:00", Err(TimeError::Invalid)),
            ("2026-10-30", Err(TimeError::Invalid)),
            ("", Err(TimeError::Invalid)),
        ] {
            let read = CaptureTime::new(text, None, None).map(|t| t.local);
            assert_eq!(read.as_deref(), expected.as_ref().map(|s| *s), "{text:?}");
        }
        // Across the whole EXIF range, exact to the nanosecond.
        let first = at("0001-01-01 00:00:00", None);
        let last = at("9999-12-31 23:59:59", Some("999999999"));
        let s = first.shift_to("9999-12-31 23:59:59.999999999").unwrap();
        assert_eq!(first.shifted(&s).unwrap(), last);
        assert_eq!(
            last.nanos().unwrap() - first.nanos().unwrap(),
            315_537_897_599_999_999_999
        );
    }

    #[test]
    fn overlay_sets_only_a_map_that_is_there() {
        let t = CaptureTime::new("2026-10-30 14:05:09", None, Some("+01:00")).unwrap();
        let mut state = serde_json::json!({"exif": {"Make": "X", "SubSecTimeOriginal": "12"}});
        overlay(&mut state, &t);
        assert_eq!(
            state["exif"],
            serde_json::json!({"Make": "X", "DateTimeOriginal": "2026-10-30 14:05:09", "OffsetTimeOriginal": "+01:00"})
        );
        let mut bare = serde_json::json!({"rating": 1});
        overlay(&mut bare, &t);
        assert_eq!(bare, serde_json::json!({"rating": 1}));
    }
}
