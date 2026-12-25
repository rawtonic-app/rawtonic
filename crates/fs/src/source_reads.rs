//! Reads of a photo's own file that must not be taken for "it holds none".
//!
//! Many facts are read from a photo's file by its path (camera, base look,
//! lens, EXIF) and are optional: a reader answers `None` both when the file
//! has no such fact and when the file could not be read. A preview may go on
//! either way; an export may not (a photo whose drive was unplugged would be
//! written without its EXIF, or at another brightness). So the readers read
//! through here, which notes on the thread every read that failed:
//! [`complete`] turns one into an error, and caches keep no answer a failed
//! read had part in ([`failures`]).

use std::cell::{Cell, RefCell};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

thread_local! {
    static FAILURES: Cell<u64> = const { Cell::new(0) };
    static LAST: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Passes `result` of reading `path` on, noting an error.
pub fn note<T>(path: &Path, result: io::Result<T>) -> io::Result<T> {
    if let Err(error) = &result {
        failed(&format!("{}: {error}", path.display()));
    }
    result
}

/// [`note`] for `result` of mapping `path` into memory. A file system that
/// refuses to map a file that can be read is no failed read: the reader goes
/// on without that fact, as it always did there.
pub fn mapped<T>(path: &Path, result: io::Result<T>) -> io::Result<T> {
    if let Err(error) = &result
        && refuses_mapping(error)
        && File::open(path).is_ok_and(|mut file| file.read(&mut [0; 1]).is_ok())
    {
        return result;
    }
    note(path, result)
}

/// Whether `error` is one of a refused mapping, not of a file that is gone
/// or a drive that failed.
fn refuses_mapping(error: &io::Error) -> bool {
    /// `ENODEV` of mmap, the same number on Linux and macOS;
    /// `ERROR_INVALID_FUNCTION` and `ERROR_NOT_SUPPORTED` on Windows.
    const CODES: &[i32] = if cfg!(windows) { &[1, 50] } else { &[19] };
    use io::ErrorKind::{InvalidInput, PermissionDenied, Unsupported};
    matches!(error.kind(), InvalidInput | PermissionDenied | Unsupported)
        || error
            .raw_os_error()
            .is_some_and(|code| CODES.contains(&code))
}

fn failed(what: &str) {
    FAILURES.with(|count| count.set(count.get() + 1));
    LAST.with(|last| *last.borrow_mut() = Some(what.to_string()));
}

/// How many reads have failed on this thread. A cache compares it from
/// before and after it asked the file: an answer is kept only when it is
/// unchanged.
pub fn failures() -> u64 {
    FAILURES.with(Cell::get)
}

/// Runs `read` and fails with the last read error when any read of a
/// photo's file failed on this thread meanwhile, whatever `read` made of it.
pub fn complete<R>(read: impl FnOnce() -> R) -> Result<R, String> {
    let before = failures();
    let result = read();
    if failures() == before {
        return Ok(result);
    }
    Err(LAST
        .with(|last| last.borrow().clone())
        .unwrap_or_else(|| "a read failed".to_string()))
}

/// [`File::open`], noting an error now and in every later read.
pub fn open(path: &Path) -> io::Result<SourceFile> {
    note(path, File::open(path)).map(SourceFile)
}

/// [`fs::read`], noting an error.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    note(path, fs::read(path))
}

/// [`fs::metadata`], noting an error.
pub fn metadata(path: &Path) -> io::Result<fs::Metadata> {
    note(path, fs::metadata(path))
}

/// A photo's open file whose failed reads are noted. Reaching its end is
/// no failure: a short file is one the reader cannot parse.
#[derive(Debug)]
pub struct SourceFile(File);

impl SourceFile {
    pub fn file(&self) -> &File {
        &self.0
    }
}

fn noted<T>(result: io::Result<T>) -> io::Result<T> {
    if let Err(error) = &result
        && error.kind() != io::ErrorKind::Interrupted
    {
        failed(&error.to_string());
    }
    result
}

impl Read for SourceFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        noted(self.0.read(buf))
    }
}

impl Seek for SourceFile {
    // Not noted: seeking before the start is a malformed file's offset.
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_read_is_an_error_even_when_its_reader_answers_none() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.raw");
        let camera = || read(&photo).ok();
        assert!(complete(camera).unwrap_err().contains("photo.raw"));
        fs::write(&photo, b"abc").unwrap();
        assert_eq!(complete(camera), Ok(Some(b"abc".to_vec())));
        // An earlier failure outside does not count.
        let _ = metadata(&dir.path().join("none"));
        assert_eq!(complete(camera), Ok(Some(b"abc".to_vec())));
        // A failure stays an error inside a nested scope that succeeded.
        assert!(
            complete(|| {
                let _ = metadata(&dir.path().join("none"));
                complete(camera).unwrap()
            })
            .is_err()
        );
    }

    #[test]
    fn a_refused_mapping_of_a_readable_file_is_no_failed_read() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.raw");
        let map = |kind: io::ErrorKind| mapped::<()>(&photo, Err(kind.into())).ok();
        let refused = io::ErrorKind::InvalidInput;
        assert!(complete(|| map(refused)).is_err(), "not there");
        fs::write(&photo, b"abc").unwrap();
        assert_eq!(complete(|| map(refused)), Ok(None));
        // Gone when it was mapped, back by now.
        assert!(complete(|| map(io::ErrorKind::NotFound)).is_err());
    }

    #[test]
    fn a_short_file_is_no_failed_read() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.raw");
        fs::write(&photo, b"abc").unwrap();
        let header = || open(&photo).ok()?.read_exact(&mut [0; 8]).ok();
        assert_eq!(complete(header), Ok(None));
    }

    /// An open file whose reads fail (a directory stands for a drive gone).
    #[cfg(unix)]
    #[test]
    fn a_read_that_fails_after_opening_is_noted() {
        let dir = tempfile::tempdir().unwrap();
        let read = || {
            let mut bytes = Vec::new();
            open(dir.path()).ok()?.read_to_end(&mut bytes).ok()
        };
        assert!(complete(read).is_err());
    }
}
