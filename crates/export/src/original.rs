//! The original of an export, from its first read to the publishing of its
//! files (EXPSRC1). A photo is published only when everything read from its
//! original was really read, from one and the same file: a drive unplugged
//! during an export otherwise leaves files without their EXIF or at another
//! brightness that count as exported.
//!
//! [`Original::begin`] notes which file it is before the decode;
//! [`Original::read`] runs whatever reads facts from it later and fails when
//! a read failed; [`Original::check`] runs right before a file is published
//! ([`crate::output::Publish`]).

use std::fs::File;
use std::path::{Path, PathBuf};

use rawtonic_fs::{FileStamp, source_reads};

/// Why an original that is not there cannot be exported (a cloud file not
/// downloaded yet is there: reading it downloads it).
pub fn missing(source: &Path) -> Option<String> {
    (!source.exists()).then(|| {
        format!(
            "{} cannot be found: the original was moved, renamed or deleted, or its drive is not connected",
            source.display()
        )
    })
}

/// Why the file at `source` cannot be exported with what was read of the
/// photo there before, when it was `seen` (None: it was not there).
pub fn replaced_since(source: &Path, seen: Option<FileStamp>) -> Option<String> {
    let now = FileStamp::followed(source).ok();
    (now != seen).then(|| missing(source).unwrap_or_else(|| changed(source)))
}

fn changed(source: &Path) -> String {
    format!(
        "{} was changed or replaced while it was exported, or its drive was disconnected in between: export it again",
        source.display()
    )
}

/// The original an export reads, as it was when the export began.
#[derive(Debug)]
pub struct Original {
    path: PathBuf,
    stamp: FileStamp,
    /// Kept open: some file systems (FAT, exFAT) number a file anew once
    /// nobody uses it, which would look like another file.
    _open: File,
}

impl Original {
    /// The file at `path` now.
    pub fn begin(path: &Path) -> Result<Self, String> {
        let unreadable = |e: std::io::Error| {
            missing(path).unwrap_or_else(|| format!("{} cannot be read: {e}", path.display()))
        };
        let open = File::open(path).map_err(unreadable)?;
        let stamp = FileStamp::followed(path).map_err(unreadable)?;
        Ok(Self {
            path: path.to_path_buf(),
            stamp,
            _open: open,
        })
    }

    /// Whether the original is still the file the export began with.
    pub fn check(&self) -> Result<(), String> {
        match FileStamp::followed(&self.path) {
            Ok(now) if now == self.stamp => Ok(()),
            Ok(_) => Err(changed(&self.path)),
            Err(e) => Err(missing(&self.path)
                .unwrap_or_else(|| format!("{} cannot be read: {e}", self.path.display()))),
        }
    }

    /// Runs `read`, which reads facts from the original on this thread, and
    /// fails when one of its reads failed or the original is not the same
    /// file before and after: "cannot be read" is never "has none".
    pub fn read<R>(&self, read: impl FnOnce() -> R) -> Result<R, String> {
        self.check()?;
        let result = source_reads::complete(read);
        self.check()?;
        result.map_err(|error| {
            // There again, and the same file: it was away for a moment.
            log::warn!(
                "{}: read failed during its export: {error}",
                self.path.display()
            );
            changed(&self.path)
        })
    }
}

/// [`Original::read`] where the caller has an original to hold to, else
/// `read` as it is (a preview, an estimate, a rendered image).
pub fn read_of<R>(original: Option<&Original>, read: impl FnOnce() -> R) -> Result<R, String> {
    match original {
        Some(original) => original.read(read),
        None => Ok(read()),
    }
}

/// Where a test can act on the original while its export runs.
#[cfg(test)]
pub(crate) mod points {
    use std::cell::RefCell;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Point {
        /// Decoded; nothing else of the render was read yet.
        Decoded,
        /// The render has its base look; the metadata is not read yet.
        Developed,
        /// The metadata is read and the file encoded, or about to stream.
        Described,
    }

    type Hook = Box<dyn FnMut(Point)>;
    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    pub(crate) struct Installed;

    impl Drop for Installed {
        fn drop(&mut self) {
            HOOK.with(|hook| hook.borrow_mut().take());
        }
    }

    /// Calls `hook` at every point this thread's exports reach, until the
    /// returned guard is dropped.
    pub(crate) fn on(hook: impl FnMut(Point) + 'static) -> Installed {
        HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
        Installed
    }

    pub(crate) fn reach(point: Point) {
        HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook(point);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn photo(dir: &Path) -> PathBuf {
        let path = dir.join("photo.raw");
        fs::write(&path, b"abc").unwrap();
        path
    }

    #[test]
    fn an_original_is_the_same_file_until_it_goes_or_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = photo(dir.path());
        let original = Original::begin(&path).unwrap();
        assert_eq!(original.check(), Ok(()));
        let away = dir.path().join("away");
        fs::rename(&path, &away).unwrap();
        let gone = missing(&path).unwrap();
        assert_eq!(original.check(), Err(gone.clone()));
        assert_eq!(Original::begin(&path).unwrap_err(), gone);
        // Another file of the same size and time.
        fs::write(&path, b"xyz").unwrap();
        let time = fs::metadata(&away).unwrap().modified().unwrap();
        let other = fs::OpenOptions::new().write(true).open(&path).unwrap();
        other.set_modified(time).unwrap();
        drop(other);
        assert_eq!(original.check(), Err(changed(&path)));
        let seen = FileStamp::followed(&away).ok();
        assert_eq!(replaced_since(&path, seen), Some(changed(&path)));
        fs::rename(&away, &path).unwrap();
        assert_eq!(replaced_since(&path, seen), None);
        assert_eq!(original.check(), Ok(()), "the same file is back");
        fs::write(&path, b"longer").unwrap();
        assert_eq!(original.check(), Err(changed(&path)));
    }

    /// Away for one read only: the checks around it see the same file.
    #[test]
    fn a_read_that_failed_is_an_error_though_the_original_is_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = photo(dir.path());
        let away = dir.path().join("away");
        let original = Original::begin(&path).unwrap();
        let read = |lost: bool| {
            original.read(|| {
                if lost {
                    fs::rename(&path, &away).unwrap();
                }
                let fact = source_reads::read(&path).ok();
                if lost {
                    fs::rename(&away, &path).unwrap();
                }
                fact
            })
        };
        assert_eq!(read(false), Ok(Some(b"abc".to_vec())));
        assert_eq!(read(true), Err(changed(&path)));
        assert_eq!(read(false), Ok(Some(b"abc".to_vec())));
    }
}
