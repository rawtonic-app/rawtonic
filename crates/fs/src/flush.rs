//! Writing files and folders through to the drive: the strongest flush the
//! volume offers, asked for in one place ([`sync_file`], [`sync_dir`]).
//! clippy refuses `File::sync_all` and `File::sync_data` everywhere else
//! (`clippy.toml`).
//!
//! On a Mac `File::sync_all` is `F_FULLFSYNC`: the data goes to the drive
//! and the drive empties its cache. A network share may not know that call
//! (SMB: ENOTSUP, a Time Machine share only for a folder), which would fail
//! every safe write there. Such a volume gets `fsync`, the most it can do: for
//! a file the server is asked to write it out; for a folder SMB reports success
//! without asking, so a new name there is only as safe as the server makes
//! it. Only the answer "I cannot do
//! that" leads there; a full or disconnected volume and an I/O error stay
//! errors. Linux (`fsync`) and Windows (`FlushFileBuffers`) have one flush.
use std::{fs::File, io, path::Path};

/// Writes `file`'s data and metadata through to the drive, as far as its
/// volume can (see the module notes). On Windows `file` needs write access.
#[cfg(not(target_vendor = "apple"))]
#[allow(clippy::disallowed_methods)]
pub fn sync_file(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Writes `file`'s data and metadata through to the drive, as far as its
/// volume can (see the module notes).
#[cfg(target_vendor = "apple")]
pub fn sync_file(file: &File) -> io::Result<()> {
    match full_flush(file) {
        Err(error) if not_offered(&error) => plain_flush(file),
        result => result,
    }
}

/// Syncs a folder's entries (a new, renamed or removed name in it) to the
/// drive, where folders can be synced (Unix); elsewhere nothing to do.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    sync_file(&File::open(dir)?)?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// The volume has no such flush (rather than failing at it). A guard, not a
/// pattern: some of these are one value on other systems.
#[cfg(target_vendor = "apple")]
fn not_offered(error: &io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| {
        [libc::ENOTSUP, libc::EOPNOTSUPP, libc::EINVAL, libc::ENOTTY].contains(&code)
    })
}

/// `F_FULLFSYNC`, which `File::sync_all` is here.
#[cfg(target_vendor = "apple")]
#[allow(clippy::disallowed_methods)]
fn full_flush(file: &File) -> io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(code) = hook::FULL.get() {
        return Err(io::Error::from_raw_os_error(code));
    }
    file.sync_all()
}

/// `fsync`, again when a signal interrupts it (as the standard library does).
#[cfg(target_vendor = "apple")]
fn plain_flush(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    #[cfg(any(test, feature = "test-support"))]
    {
        hook::PLAIN_CALLS.set(hook::PLAIN_CALLS.get() + 1);
        if let Some(code) = hook::PLAIN.get() {
            return Err(io::Error::from_raw_os_error(code));
        }
    }
    loop {
        // SAFETY: `fsync` on a descriptor `file` keeps open.
        if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// What a volume answers to the two flushes, on this thread until changed
/// (`None`: the real call).
#[cfg(all(target_vendor = "apple", any(test, feature = "test-support")))]
pub mod hook {
    use std::cell::Cell;
    thread_local! {
        /// The error `F_FULLFSYNC` answers.
        pub static FULL: Cell<Option<i32>> = const { Cell::new(None) };
        /// The error `fsync` answers after that.
        pub static PLAIN: Cell<Option<i32>> = const { Cell::new(None) };
        /// How often `fsync` was asked for instead.
        pub static PLAIN_CALLS: Cell<usize> = const { Cell::new(0) };
    }

    /// Runs `work` on a volume that answers `F_FULLFSYNC` with `full`.
    pub fn with_full<T>(full: i32, work: impl FnOnce() -> T) -> T {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FULL.set(None);
            }
        }
        let _reset = Reset;
        FULL.set(Some(full));
        work()
    }
}

// Only Apple systems have two flushes to choose from; Linux and Windows
// pass `sync_file` straight on to the one they have.
#[cfg(all(test, target_vendor = "apple"))]
mod tests {
    use super::*;
    use std::fs;

    fn code(result: io::Result<()>) -> Option<i32> {
        result.map_or_else(|e| e.raw_os_error(), |()| None)
    }

    #[test]
    fn a_volume_that_cannot_empty_its_cache_gets_a_plain_flush() {
        let dir = tempfile::tempdir().unwrap();
        let file = File::create(dir.path().join("a")).unwrap();
        for answer in [libc::ENOTSUP, libc::EOPNOTSUPP, libc::EINVAL, libc::ENOTTY] {
            hook::PLAIN_CALLS.set(0);
            hook::with_full(answer, || {
                sync_file(&file).unwrap();
                sync_dir(dir.path()).unwrap();
            });
            assert_eq!(hook::PLAIN_CALLS.get(), 2, "{answer}");
        }
        // The plain flush failing is an error, not a success.
        hook::PLAIN.set(Some(libc::EIO));
        let failed = hook::with_full(libc::ENOTSUP, || sync_file(&file));
        hook::PLAIN.set(None);
        assert_eq!(code(failed), Some(libc::EIO));
    }

    #[test]
    fn a_failed_flush_stays_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = File::create(dir.path().join("a")).unwrap();
        hook::PLAIN_CALLS.set(0);
        for answer in [
            libc::EIO,
            libc::ENOSPC,
            libc::EDQUOT,
            libc::ENOTCONN,
            libc::ETIMEDOUT,
            libc::ESTALE,
            libc::EBADF,
        ] {
            hook::with_full(answer, || {
                assert_eq!(code(sync_file(&file)), Some(answer));
                assert_eq!(code(sync_dir(dir.path())), Some(answer));
            });
        }
        assert_eq!(hook::PLAIN_CALLS.get(), 0, "no second try");
    }

    #[test]
    fn a_volume_that_can_is_flushed_once() {
        let dir = tempfile::tempdir().unwrap();
        hook::PLAIN_CALLS.set(0);
        sync_file(&File::create(dir.path().join("a")).unwrap()).unwrap();
        sync_dir(dir.path()).unwrap();
        assert_eq!(hook::PLAIN_CALLS.get(), 0);
    }

    /// Every safe write of this crate works on such a volume, and reports a
    /// failed flush without publishing anything.
    #[test]
    fn safe_writes_go_through_the_flush() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.xmp");
        hook::with_full(libc::ENOTSUP, || {
            crate::atomic_write(&path, b"one").unwrap();
            assert!(crate::write_if_unchanged(&path, Some(b"one"), b"two").unwrap());
            crate::staging::Staging::new_in(dir.path(), "job-", "owner").unwrap();
        });
        hook::with_full(libc::ENOSPC, || {
            crate::atomic_write(&path, b"three").unwrap_err();
            crate::write_if_unchanged(&path, Some(b"two"), b"three").unwrap_err();
        });
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
