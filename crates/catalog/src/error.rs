//! The error of this crate's public functions: the conditions callers tell
//! apart, and every other failure with its unchanged message.

use rawtonic_metadata::MetadataError;
use rawtonic_runtime::Cancelled;
use std::{
    io,
    path::{Path, PathBuf},
};

/// A failed or stopped library operation. The messages are the ones users
/// see (and the app's error codes depend on), so they never change.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    /// A folder scan was stopped (`SyncOptions::cancel`):
    /// "Synchronization cancelled".
    #[error(transparent)]
    Cancelled(#[from] Cancelled),
    /// An album, group or smart album id the library does not hold.
    #[error("Unknown album")]
    UnknownAlbum,
    /// A sidecar write refused because the photograph is offline.
    #[error("The photograph is offline; its XMP is written when it is back")]
    XmpOffline,
    /// A sidecar read or write failed; `MetadataError::XmpConflict` when
    /// it changed outside Rawtonic ([`CatalogError::is_xmp_conflict`]).
    #[error(transparent)]
    Metadata(#[from] MetadataError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// A write or WAL setup could not allocate storage on this library's drive.
    #[error("The drive with this library is full: {}\n{cause:#}", directory.display())]
    DriveFull {
        directory: PathBuf,
        #[source]
        cause: Box<CatalogError>,
    },
    /// Any other failure; `{:#}` shows its causes as before. A condition
    /// above reported with context is one of these; the `is_…` methods
    /// find it.
    #[error(transparent)]
    Other(anyhow::Error),
}

impl CatalogError {
    /// Whether the scan was stopped, also inside another error's context.
    pub fn is_cancelled(&self) -> bool {
        self.any(&|e| matches!(e, Self::Cancelled(_)), &|cause| {
            cause.is::<Cancelled>()
        })
    }

    /// Whether another connection held the library's write lock longer
    /// than this one waits (SQLite BUSY or LOCKED): worth trying again.
    pub fn is_busy(&self) -> bool {
        let sqlite = |e: &rusqlite::Error| {
            matches!(
                e.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
            )
        };
        self.any(&|e| matches!(e, Self::Sqlite(e) if sqlite(e)), &|cause| {
            cause.downcast_ref::<rusqlite::Error>().is_some_and(sqlite)
        })
    }

    /// Adds the library path when the cause is a full drive. SQLite's WAL
    /// and shared-memory I/O errors also need evidence from that drive.
    pub fn on_library_drive(self, directory: &Path) -> Self {
        self.classify_drive(directory, false, || {
            rawtonic_fs::volume::space(directory)
                .ok()
                .map(|space| space.free)
        })
    }

    pub(crate) fn on_wal_drive(self, directory: &Path) -> Self {
        self.classify_drive(directory, true, || {
            rawtonic_fs::volume::space(directory)
                .ok()
                .map(|space| space.free)
        })
    }

    fn classify_drive(
        self,
        directory: &Path,
        opening_wal: bool,
        free_bytes: impl FnOnce() -> Option<u64>,
    ) -> Self {
        use rusqlite::ffi;
        let storage_full = |e: &io::Error| e.kind() == io::ErrorKind::StorageFull;
        let has_sqlite_code = |matches: &dyn Fn(i32) -> bool| {
            let sqlite =
                |e: &rusqlite::Error| e.sqlite_error().is_some_and(|e| matches(e.extended_code));
            self.any(&|e| matches!(e, Self::Sqlite(e) if sqlite(e)), &|cause| {
                cause.downcast_ref::<rusqlite::Error>().is_some_and(sqlite)
            })
        };
        let full = self.any(
            &|e| matches!(e, Self::Io(e) | Self::Metadata(MetadataError::Io(e)) if storage_full(e)),
            &|cause| cause.downcast_ref::<io::Error>().is_some_and(storage_full),
        ) || has_sqlite_code(&|code| code == ffi::SQLITE_FULL);
        let wal_io = || {
            has_sqlite_code(&|code| {
                // A zero-block volume may refuse creation of the side
                // files as CANTOPEN before SQLite can try to extend them.
                (opening_wal && code == ffi::SQLITE_CANTOPEN)
                    || matches!(
                        code,
                        ffi::SQLITE_IOERR_SHMOPEN
                            | ffi::SQLITE_IOERR_SHMSIZE
                            | ffi::SQLITE_IOERR_SHMMAP
                            | ffi::SQLITE_IOERR_WRITE
                            | ffi::SQLITE_IOERR_TRUNCATE
                            | ffi::SQLITE_IOERR_FSYNC
                    )
            })
        };
        if full || (wal_io() && free_bytes() == Some(0)) {
            Self::DriveFull {
                directory: directory.to_path_buf(),
                cause: Box::new(self),
            }
        } else {
            self
        }
    }

    /// Whether the photograph is offline, also inside context.
    pub fn is_xmp_offline(&self) -> bool {
        self.any(&|e| matches!(e, Self::XmpOffline), &|_| false)
    }

    /// Whether a sidecar changed outside Rawtonic, also inside context.
    pub fn is_xmp_conflict(&self) -> bool {
        self.any(
            &|e| matches!(e, Self::Metadata(MetadataError::XmpConflict)),
            &|cause| {
                cause
                    .downcast_ref::<MetadataError>()
                    .is_some_and(|m| matches!(m, MetadataError::XmpConflict))
            },
        )
    }

    fn any(
        &self,
        own: &dyn Fn(&Self) -> bool,
        cause: &dyn Fn(&(dyn std::error::Error + 'static)) -> bool,
    ) -> bool {
        if own(self) {
            return true;
        }
        let Self::Other(error) = self else {
            return false;
        };
        error
            .chain()
            .any(|c| cause(c) || c.downcast_ref::<Self>().is_some_and(|e| e.any(own, cause)))
    }
}

/// An `anyhow` error that is a `CatalogError`, a stop or a metadata error
/// (not one wrapped in context) becomes that error again, so a variant
/// survives a helper returning `anyhow::Result`.
impl From<anyhow::Error> for CatalogError {
    fn from(error: anyhow::Error) -> Self {
        let head: &(dyn std::error::Error + 'static) = &*error;
        if head.is::<Self>() {
            return error.downcast::<Self>().unwrap_or_else(Self::Other);
        }
        if let Some(cancelled) = head.downcast_ref::<Cancelled>() {
            return Self::Cancelled(*cancelled);
        }
        if head.is::<MetadataError>() {
            return error
                .downcast::<MetadataError>()
                .map_or_else(Self::Other, Self::Metadata);
        }
        Self::Other(error)
    }
}

/// Failures callers never tell apart, kept as `anyhow` did (`Other`, with
/// the same text and causes), so `?` works on them in public functions.
macro_rules! other_from {
    ($($error:ty),+ $(,)?) => {
        $(impl From<$error> for CatalogError {
            fn from(error: $error) -> Self {
                Self::Other(error.into())
            }
        })+
    };
}

other_from!(
    serde_json::Error,
    std::num::TryFromIntError,
    rawtonic_metadata::culling::FlagOutOfRange,
    crate::capture_time::TimeError,
);

/// `anyhow::bail!` for functions returning either `anyhow::Result` or
/// `Result<_, CatalogError>`.
macro_rules! bail {
    ($($message:tt)+) => {
        return Err(anyhow::anyhow!($($message)+).into())
    };
}

/// `anyhow::ensure!` for functions returning either `anyhow::Result` or
/// `Result<_, CatalogError>`.
macro_rules! ensure {
    ($condition:expr, $($message:tt)+) => {
        if !$condition {
            $crate::error::bail!($($message)+);
        }
    };
}

pub(crate) use {bail, ensure};

#[cfg(test)]
mod tests {
    use super::*;

    // Opt-in: the caller supplies only a private disk image, first with space
    // to create the library, then full to exercise SQLite's real WAL failure.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a disposable mounted macOS disk image"]
    fn expmsg1_library_on_disk_image() {
        use std::path::PathBuf;
        let directory = PathBuf::from(std::env::var_os("RAWTONIC_TEST_LIBRARY_IMAGE").unwrap());
        if !directory.exists() {
            crate::Library::create(&directory, "Disk image test", crate::Mode::Session).unwrap();
            return;
        }
        let space = rawtonic_fs::volume::space(&directory).unwrap();
        assert!(space.free == 0, "{space:?}");
        let error = crate::Library::open(&directory)
            .err()
            .expect("full library")
            .to_string();
        assert!(
            error.starts_with("The drive with this library is full"),
            "{error}"
        );
        assert!(error.contains(&*directory.to_string_lossy()), "{error}");
        println!("{error}");
    }

    #[test]
    fn expmsg1_full_storage_is_distinct_from_a_locked_or_damaged_database() {
        use rusqlite::{Connection, ffi};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE photos (data BLOB); PRAGMA max_page_count = 2")
            .unwrap();
        let full = conn
            .execute("INSERT INTO photos VALUES (zeroblob(65536))", [])
            .unwrap_err();
        assert_eq!(
            full.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DiskFull)
        );
        let classify = |error: CatalogError| error.classify_drive(dir.path(), false, || Some(0));
        assert!(matches!(
            classify(full.into()),
            CatalogError::DriveFull { .. }
        ));
        assert!(matches!(
            classify(io::Error::from(io::ErrorKind::StorageFull).into()),
            CatalogError::DriveFull { .. }
        ));

        let other = Connection::open(&path).unwrap();
        other.busy_timeout(std::time::Duration::ZERO).unwrap();
        conn.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let locked = other
            .execute("INSERT INTO photos VALUES (NULL)", [])
            .unwrap_err();
        let locked = classify(locked.into());
        assert!(locked.is_busy());

        let damaged_path = dir.path().join("damaged.sqlite");
        rawtonic_fs::atomic_write(&damaged_path, vec![b'x'; 4096]).unwrap();
        let damaged = Connection::open(damaged_path)
            .unwrap()
            .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .unwrap_err();
        assert_eq!(
            damaged.sqlite_error_code(),
            Some(rusqlite::ErrorCode::NotADatabase)
        );
        assert!(!matches!(
            classify(damaged.into()),
            CatalogError::DriveFull { .. }
        ));

        let shm_error = || {
            CatalogError::from(
                anyhow::Error::from(rusqlite::Error::SqliteFailure(
                    ffi::Error::new(ffi::SQLITE_IOERR_SHMSIZE),
                    None,
                ))
                .context("Read the library database journal mode"),
            )
        };
        assert!(matches!(
            classify(shm_error()),
            CatalogError::DriveFull { .. }
        ));
        assert!(!matches!(
            shm_error().classify_drive(dir.path(), false, || Some(4096)),
            CatalogError::DriveFull { .. }
        ));
    }

    #[test]
    fn a_held_write_lock_is_busy_also_inside_context() {
        let locked = || {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                None,
            )
        };
        assert!(CatalogError::from(locked()).is_busy());
        assert!(
            CatalogError::Other(anyhow::Error::from(locked()).context("writing facts")).is_busy()
        );
        assert!(!CatalogError::UnknownAlbum.is_busy());
        assert!(!CatalogError::from(rusqlite::Error::QueryReturnedNoRows).is_busy());
    }

    #[test]
    fn messages_stay_as_users_see_them() {
        assert_eq!(
            CatalogError::from(crate::folder_sync::stopped()).to_string(),
            "Synchronization cancelled"
        );
        assert_eq!(CatalogError::UnknownAlbum.to_string(), "Unknown album");
        assert_eq!(
            CatalogError::XmpOffline.to_string(),
            "The photograph is offline; its XMP is written when it is back"
        );
        assert_eq!(
            CatalogError::from(MetadataError::XmpConflict).to_string(),
            "XMP conflict: external changes must be reviewed"
        );
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
        assert_eq!(CatalogError::from(io).to_string(), "gone");
        assert_eq!(
            CatalogError::from(rusqlite::Error::QueryReturnedNoRows).to_string(),
            rusqlite::Error::QueryReturnedNoRows.to_string()
        );
        let other = CatalogError::from(anyhow::anyhow!("root").context("Adding"));
        assert_eq!(other.to_string(), "Adding");
        assert_eq!(format!("{other:#}"), "Adding: root");
        assert_eq!(format!("{:#}", anyhow::Error::from(other)), "Adding: root");
    }

    #[test]
    fn conditions_are_found_with_or_without_context() {
        let offline = CatalogError::from(anyhow::Error::from(CatalogError::XmpOffline));
        assert!(matches!(offline, CatalogError::XmpOffline) && offline.is_xmp_offline());
        let conflict = anyhow::Error::from(MetadataError::XmpConflict).context("Existing XMP");
        let conflict = CatalogError::from(conflict);
        assert!(matches!(conflict, CatalogError::Other(_)) && conflict.is_xmp_conflict());
        assert_eq!(
            format!("{conflict:#}"),
            "Existing XMP: XMP conflict: external changes must be reviewed"
        );
        let stopped = anyhow::Error::new(crate::folder_sync::stopped()).context("Scanning");
        assert!(CatalogError::from(stopped).is_cancelled());
        let plain = CatalogError::from(anyhow::anyhow!("Disk full"));
        assert!(!plain.is_cancelled() && !plain.is_xmp_offline() && !plain.is_xmp_conflict());
    }
}
