//! Writing export files: never over an existing file, except the previous
//! export a Replace if changed replaces and the file a user confirmed
//! replacing in Save As.
use std::fs;
use std::io;
use std::path::Path;

use crate::original::Original;

/// The folder a file at `path` is created in (`.` for a bare file name).
pub fn output_folder(path: &Path) -> Option<&Path> {
    path.parent().map(|parent| {
        if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        }
    })
}

/// Writes `bytes` to a new file at `path` through a synced temporary file
/// beside it; fails if `path` exists. The file gets the permissions of any
/// new file (the umask's), not the temporary file's owner-only ones.
pub fn write_new_output(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    use std::io::Write;
    write_new_output_with(path.as_ref(), |file| file.write_all(bytes.as_ref()))
}

/// [`write_new_output`] with the file's content written by `fill` into the
/// temporary file (empty, at position 0), so a large file is streamed in
/// rather than built in memory. When `fill` fails, the temporary file is
/// removed and nothing is published.
pub fn write_new_output_with(
    path: &Path,
    fill: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    write_new_output_while(path, fill, &|| Ok(()))
}

/// [`write_new_output_with`], published only when `still` agrees right
/// before.
fn write_new_output_while(
    path: &Path,
    fill: impl FnOnce(&mut fs::File) -> io::Result<()>,
    still: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let parent = output_folder(path).ok_or_else(|| io::Error::other("Missing output folder"))?;
    let prefix = rawtonic_fs::temp::prefix_for(path);
    let mut builder = tempfile::Builder::new();
    builder.prefix(&prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut temp = builder.tempfile_in(parent)?;
    fill(temp.as_file_mut())?;
    rawtonic_fs::sync_file(temp.as_file())?;
    still()?;
    rawtonic_fs::no_clobber::persist(temp, path)?;
    rawtonic_fs::sync_dir(parent)?;
    Ok(())
}

/// Replaces the previous export at `path` (`previous`, of `source`) with
/// the content `fill` writes into a synced temporary file beside it, in one
/// atomic rename (`rawtonic_fs::replace_existing_while`). The file must
/// still be that export, byte for byte, and, right before each rename
/// attempt (after that check, however long it took), not have become a
/// photo since it was planned (`is_original`, the rule planning used:
/// edited with a sidecar or added to a library while the export rendered);
/// otherwise, when `fill` fails or `still` (asked right before each rename
/// attempt too) does not agree, nothing changes at `path` and the temporary
/// file is gone.
pub fn replace_previous_output_with(
    path: &Path,
    previous: &crate::existing_files::Recorded,
    source: &str,
    is_original: &dyn Fn(&Path) -> bool,
    fill: impl FnOnce(&mut fs::File) -> io::Result<()>,
    still: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let parent = output_folder(path).ok_or_else(|| io::Error::other("Missing output folder"))?;
    let mut temp = tempfile::Builder::new()
        .prefix(&rawtonic_fs::temp::prefix_for(path))
        .tempfile_in(parent)?;
    fill(temp.as_file_mut())?;
    rawtonic_fs::sync_file(temp.as_file())?;
    rawtonic_fs::replace_existing_while(
        temp,
        path,
        |path| previous.is_export_of(path, source),
        &|| {
            if is_original(path) {
                anyhow::bail!(
                    "{} became a photo of a library or got a saved edit while it was \
                     exported; it is not replaced. Export again to keep both",
                    path.display()
                );
            }
            Ok(still()?)
        },
    )
    .map_err(io::Error::other)
}

/// Replaces the file at `path` the user confirmed replacing (Save As, the
/// save panel's Replace; `confirmed` the file as it was then) with the content
/// `fill` writes into a synced temporary file beside it, in one atomic
/// rename (`rawtonic_fs::replace_confirmed`). A `protected` path (a photo,
/// its sidecar), a file changed since it was confirmed, a failing `fill`,
/// an export `cancelled` before the swap or `still` not agreeing leave
/// `path` as it was, without a temporary file.
pub fn replace_confirmed_output_with(
    path: &Path,
    confirmed: &rawtonic_fs::ConfirmedFile,
    protected: &dyn Fn(&Path) -> bool,
    cancelled: &dyn Fn() -> bool,
    fill: impl FnOnce(&mut fs::File) -> io::Result<()>,
    still: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let parent = output_folder(path).ok_or_else(|| io::Error::other("Missing output folder"))?;
    if path.symlink_metadata().is_ok() && protected(path) {
        return Err(io::Error::other(format!(
            "{} is a photo or one of its files; it is not replaced",
            path.display()
        )));
    }
    // Owner-only while it is written: the replaced file's permissions are
    // given to it right before it is swapped in.
    let mut temp = tempfile::Builder::new()
        .prefix(&rawtonic_fs::temp::prefix_for(path))
        .tempfile_in(parent)?;
    fill(temp.as_file_mut())?;
    rawtonic_fs::sync_file(temp.as_file())?;
    let stopped = || cancelled() || still().is_err();
    rawtonic_fs::replace_confirmed(temp, path, confirmed, protected, &stopped)
        .map_err(io::Error::other)
}

/// How an export file is published: as a new file, over the previous
/// export of the same photo (Replace if changed), or over the file the
/// user confirmed replacing (Save As).
#[derive(Clone, Copy)]
pub enum Publish<'a> {
    New,
    /// `is_original`: the library-photo guard planning used
    /// (`History::is_original`), asked again right before the swap.
    Replace {
        previous: &'a crate::existing_files::Recorded,
        source: &'a str,
        is_original: &'a dyn Fn(&Path) -> bool,
    },
    /// `cancelled`: asked right before the swap (a cancelled export
    /// replaces nothing).
    Confirmed {
        confirmed: &'a rawtonic_fs::ConfirmedFile,
        protected: &'a dyn Fn(&Path) -> bool,
        cancelled: &'a dyn Fn() -> bool,
    },
}

/// The size and SHA-256 of a file as an export wrote it, taken from its
/// temporary file before it is published: what its record certifies, never
/// whatever is at its path later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub size: u64,
    pub sha256: String,
}

impl Written {
    fn of(file: &mut fs::File) -> io::Result<Self> {
        use std::io::{Seek, SeekFrom, Write};
        file.flush()?;
        let size = file.seek(SeekFrom::End(0))?;
        file.seek(SeekFrom::Start(0))?;
        let sha256 = rawtonic_fs::sha256_hex_read(file)?;
        Ok(Self { size, sha256 })
    }
}

impl Publish<'_> {
    /// Publishes the file `fill` writes at `path` (see
    /// [`write_new_output_with`], [`replace_previous_output_with`]); returns
    /// what was written.
    pub fn write_with(
        self,
        path: &Path,
        fill: impl FnOnce(&mut fs::File) -> io::Result<()>,
    ) -> io::Result<Written> {
        self.write_while(path, fill, &|| Ok(()), |_| Ok(()))
    }

    /// [`Self::write_with`] of a file made from `original`: published only
    /// when that is still the same file right before.
    pub fn write_of(
        self,
        path: &Path,
        original: Option<&Original>,
        fill: impl FnOnce(&mut fs::File) -> io::Result<()>,
    ) -> Result<Written, String> {
        while_original(path, original, |still| {
            self.write_while(path, fill, still, |_| Ok(()))
        })
    }

    fn write_while(
        self,
        path: &Path,
        fill: impl FnOnce(&mut fs::File) -> io::Result<()>,
        still: &dyn Fn() -> io::Result<()>,
        note: impl FnOnce(&Written) -> io::Result<()>,
    ) -> io::Result<Written> {
        let mut written = None;
        let fill = |file: &mut fs::File| {
            fill(file)?;
            let receipt = Written::of(file)?;
            note(&receipt)?;
            written = Some(receipt);
            Ok(())
        };
        match self {
            Publish::New => write_new_output_while(path, fill, still)?,
            Publish::Replace {
                previous,
                source,
                is_original,
            } => replace_previous_output_with(path, previous, source, is_original, fill, still)?,
            Publish::Confirmed {
                confirmed,
                protected,
                cancelled,
            } => replace_confirmed_output_with(path, confirmed, protected, cancelled, fill, still)?,
        }
        written.ok_or_else(|| io::Error::other("Nothing was written"))
    }

    /// Record the finished temporary file before publication. A crash on
    /// either side of the rename can then be resolved by checking its bytes.
    pub fn write_export_noting(
        self,
        path: &Path,
        encoded: crate::export_processing::EncodedExport,
        note: impl FnOnce(&Written) -> io::Result<()>,
    ) -> Result<Written, String> {
        while_original(path, encoded.original(), |still| {
            self.write_while(
                path,
                |file| encoded.write_to(file).map_err(io::Error::other),
                still,
                note,
            )
        })
    }

    /// [`Self::write_with`] of an encoded export.
    pub fn write_export(
        self,
        path: &Path,
        encoded: crate::export_processing::EncodedExport,
    ) -> Result<Written, String> {
        self.write_export_noting(path, encoded, |_| Ok(()))
    }
}

/// Runs `write` with the check it makes right before it publishes: that
/// `original` is still the file the export was made from. Its error says
/// what happened to the original, not that the file could not be written.
fn while_original<T>(
    path: &Path,
    original: Option<&Original>,
    write: impl FnOnce(&dyn Fn() -> io::Result<()>) -> io::Result<T>,
) -> Result<T, String> {
    let lost = std::cell::RefCell::new(None);
    let still = || match original.map_or(Ok(()), Original::check) {
        Ok(()) => Ok(()),
        Err(error) => {
            *lost.borrow_mut() = Some(error.clone());
            Err(io::Error::other(error))
        }
    };
    let written = write(&still);
    written.map_err(|e| {
        lost.take()
            .unwrap_or_else(|| format!("Failed to write file to '{}': {}", path.display(), e))
    })
}

/// Writes an export file to a new file at `path` (never over an existing
/// one), a TIFF encoded straight into the temporary file.
pub fn write_new_export(
    path: &Path,
    encoded: crate::export_processing::EncodedExport,
) -> Result<(), String> {
    while_original(path, encoded.original(), |still| {
        write_new_output_while(
            path,
            |file| encoded.write_to(file).map_err(io::Error::other),
            still,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outputs_are_never_written_over_and_open_like_any_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        write_new_output(&path, b"one").unwrap();
        assert!(write_new_output(&path, b"two").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"one");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let plain = dir.path().join("plain");
            fs::write(&plain, b"").unwrap();
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                fs::metadata(&plain).unwrap().permissions().mode() & 0o777
            );
        }
    }

    #[test]
    fn only_the_recorded_previous_export_is_replaced() {
        use crate::existing_files::ExportRecords;
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let records = ExportRecords::open(&dir.path().join("records.sqlite")).unwrap();
        let path = dir.path().join("photo.jpg");
        write_new_output(&path, b"export one").unwrap();
        records.record(&path, "/a.raf", "v1").unwrap();
        let previous = records.get(&path).unwrap().unwrap();
        let replace = Publish::Replace {
            previous: &previous,
            source: "/a.raf",
            is_original: &|_| false,
        };
        replace
            .write_with(&path, |file| file.write_all(b"export two"))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"export two");
        // The file is no longer the recorded one: the same replace refuses.
        assert!(
            replace
                .write_with(&path, |file| file.write_all(b"export three"))
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"export two");
        // Never another photo's, and a failed encode publishes nothing.
        records.record(&path, "/a.raf", "v2").unwrap();
        let previous = records.get(&path).unwrap().unwrap();
        let other = Publish::Replace {
            previous: &previous,
            source: "/b.raf",
            is_original: &|_| false,
        };
        assert!(other.write_with(&path, |f| f.write_all(b"b")).is_err());
        let own = Publish::Replace {
            previous: &previous,
            source: "/a.raf",
            is_original: &|_| false,
        };
        assert!(
            own.write_with(&path, |_| Err(io::Error::other("encoder failed")))
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"export two");
        // Became a photo while it rendered (an edit saved on it, the
        // bytes unchanged): asked right before the swap, not replaced.
        let edited = Publish::Replace {
            previous: &previous,
            source: "/a.raf",
            is_original: &|p| p == path,
        };
        let error = edited
            .write_with(&path, |f| f.write_all(b"export three"))
            .unwrap_err();
        assert!(error.to_string().contains("not replaced"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"export two");
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|name| rawtonic_fs::temp::is_temp_name(name))
            .collect();
        assert!(names.is_empty(), "{names:?}");
    }

    #[test]
    fn a_confirmed_file_is_replaced_and_kept_when_writing_fails() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("print.jpg");
        let original = dir.path().join("DSC_0001.NEF");
        fs::write(&path, b"another program's print").unwrap();
        fs::write(&original, b"raw").unwrap();
        let protected = |p: &Path| p == original;
        let print = rawtonic_fs::ConfirmedFile::read(&path).unwrap();
        let raw = rawtonic_fs::ConfirmedFile::read(&original).unwrap();
        let confirmed = |p: &Path| Publish::Confirmed {
            confirmed: if p == path { &print } else { &raw },
            protected: &protected,
            cancelled: &|| false,
        };
        // The encoder fails: the confirmed file stays, no temporary file.
        let failed = confirmed(&path).write_with(&path, |file| {
            file.write_all(b"half")?;
            Err(io::Error::other("encoder failed"))
        });
        assert!(failed.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"another program's print");
        // The photo itself is never replaced, even confirmed.
        assert!(
            confirmed(&original)
                .write_with(&original, |f| f.write_all(b"jpeg"))
                .is_err()
        );
        assert_eq!(fs::read(&original).unwrap(), b"raw");
        let written = confirmed(&path)
            .write_with(&path, |file| file.write_all(b"the export"))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"the export");
        assert_eq!(written.size, 10);
        let mut names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["DSC_0001.NEF", "print.jpg"]);
    }

    #[test]
    fn a_file_whose_writing_fails_is_never_published() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.tif");
        let failed = write_new_output_with(&path, |file| {
            file.write_all(b"half a file")?;
            Err(io::Error::other("encoder failed"))
        });
        assert!(failed.is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
