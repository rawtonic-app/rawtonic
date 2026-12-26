//! Publishing a finished temporary file under a new name, never replacing
//! a file that is there and never showing a part of the new one.
//!
//! - [`persist`] renames the temporary file exclusively
//!   ([`crate::rename_no_clobber`], decision D3). Where the volume has
//!   neither an exclusive rename nor hard links (exFAT and FAT on macOS), it
//!   claims the name with an empty placeholder of its own and renames the
//!   file over that. The bytes are never written a second time: whatever
//!   fails (a full drive, a pulled one), the final name holds the whole file
//!   or nothing. A crash or a lost drive between the claim and the rename
//!   leaves the empty placeholder, never a cut-off file; a reader of files
//!   published here takes an empty one for a file that was not published.
//! - [`persist_in_own_folder`], for a folder only one writer uses (made by
//!   it, like a tether transfer slot), checks that the name is free and
//!   renames: nothing else creates names there to race the check, and not
//!   even a crash leaves a placeholder a recovery could take for a file.
use std::fs;
use std::io;
use std::path::Path;
use tempfile::{NamedTempFile, PersistError};

/// Publishes `temp` (synced by the caller) at `path`; fails with
/// `AlreadyExists` if `path` exists. On any failure `temp` is removed. The
/// caller syncs the folder.
pub fn persist(temp: NamedTempFile, path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let mut temp = temp;
        crate::rename_no_clobber(temp.path(), path)?;
        // Its old name is free again, for whoever takes it.
        temp.disable_cleanup(true);
        Ok(())
    }
    // Windows renames exclusively everywhere; tempfile also clears the
    // file's "temporary" attribute.
    #[cfg(not(unix))]
    exclusive_rename(temp, path).map_err(|e| e.error)
}

/// [`persist`] for a folder no other writer creates names in: without an
/// exclusive rename, it checks the name is free and renames (atomic).
pub fn persist_in_own_folder(temp: NamedTempFile, path: &Path) -> io::Result<()> {
    persist_in_own_folder_with(temp, path, exclusive_rename)
}

fn exclusive_rename(temp: NamedTempFile, path: &Path) -> Result<(), PersistError> {
    temp.persist_noclobber(path).map(drop)
}

/// `exclusive`, or a checked rename where the volume cannot do one (a test
/// injects such a volume).
fn persist_in_own_folder_with(
    temp: NamedTempFile,
    path: &Path,
    exclusive: impl FnOnce(NamedTempFile, &Path) -> Result<(), PersistError>,
) -> io::Result<()> {
    match exclusive(temp, path) {
        Ok(()) => Ok(()),
        Err(e) if unsupported(&e.error) => rename_if_free(e.file, path),
        Err(e) => Err(e.error),
    }
}

fn rename_if_free(temp: NamedTempFile, path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", path.display()),
        ));
    }
    temp.persist(path).map(drop).map_err(|e| e.error)
}

/// An exclusive rename or hard link the volume cannot do (rather than one
/// refused because the name exists, or for lack of space or permission).
fn unsupported(error: &io::Error) -> bool {
    #[cfg(unix)]
    // A guard, not a pattern: ENOTSUP and EOPNOTSUPP are one value on Linux
    // and two on macOS.
    return error.raw_os_error().is_some_and(|code| {
        [
            libc::ENOTSUP,
            libc::EOPNOTSUPP,
            libc::EINVAL,
            libc::ENOSYS,
            libc::EPERM,
        ]
        .contains(&code)
    });
    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::test_hooks as hook;
    use std::io::Write;
    use std::os::unix::fs::MetadataExt;

    fn temp_with(dir: &Path, bytes: &[u8]) -> NamedTempFile {
        let mut temp = NamedTempFile::new_in(dir).unwrap();
        temp.write_all(bytes).unwrap();
        crate::sync_file(temp.as_file()).unwrap();
        temp
    }

    /// The next publication meets a volume without an exclusive rename and
    /// without hard links (exFAT on macOS).
    fn no_exclusive_rename_nor_links() {
        hook::RENAME.set(Some(libc::ENOTSUP));
        hook::LINK.set(Some(libc::ENOTSUP));
    }

    fn reset() {
        for answer in [
            &hook::RENAME,
            &hook::LINK,
            &hook::UNLINK,
            &hook::CLAIM,
            &hook::OVER,
        ] {
            answer.set(None);
        }
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn without_exclusive_rename_or_links_the_file_itself_gets_the_name() {
        reset();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        let temp = temp_with(dir.path(), b"pixels");
        let before = temp.as_file().metadata().unwrap();
        no_exclusive_rename_nor_links();
        persist(temp, &path).unwrap();
        let after = fs::metadata(&path).unwrap();
        assert_eq!(after.ino(), before.ino(), "renamed, not written again");
        assert_eq!(after.mode(), before.mode());
        assert_eq!(fs::read(&path).unwrap(), b"pixels");
        assert_eq!(entries(dir.path()), ["photo.jpg"]);
    }

    #[test]
    fn a_taken_name_is_refused_on_every_volume() {
        for exclusive in [true, false] {
            reset();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("photo.jpg");
            fs::write(&path, b"the user's").unwrap();
            let temp = temp_with(dir.path(), b"new");
            if !exclusive {
                no_exclusive_rename_nor_links();
            }
            let error = persist(temp, &path).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&path).unwrap(), b"the user's");
            assert_eq!(entries(dir.path()), ["photo.jpg"]);
        }
    }

    /// Whichever step fails: nothing under the final name, no temporary file.
    #[test]
    fn a_failure_at_any_step_leaves_no_file() {
        let none = Some(libc::ENOTSUP);
        // (exclusive rename, link, old name's removal, claim, rename over it)
        for (rename, link, unlink, claim, over) in [
            (Some(libc::ENOSPC), None, None, None, None),
            (none, Some(libc::ENOSPC), None, None, None),
            (none, None, Some(libc::EIO), None, None),
            (none, none, None, Some(libc::ENOSPC), None),
            (none, none, None, none, None),
            (none, none, None, None, Some(libc::ENOSPC)),
            (none, none, None, None, Some(libc::EIO)),
        ] {
            reset();
            let dir = tempfile::tempdir().unwrap();
            let temp = temp_with(dir.path(), b"pixels");
            hook::RENAME.set(rename);
            hook::LINK.set(link);
            hook::UNLINK.set(unlink);
            hook::CLAIM.set(claim);
            hook::OVER.set(over);
            let step = format!("{rename:?} {link:?} {unlink:?} {claim:?} {over:?}");
            assert!(
                persist(temp, &dir.path().join("photo.jpg")).is_err(),
                "{step}"
            );
            assert_eq!(entries(dir.path()), Vec::<String>::new(), "{step}");
        }
        reset();
    }

    /// Several writers in one folder (an export's workers), each file under
    /// its own name and all of them after one shared name: every file is
    /// whole, and the shared name goes to exactly one. `RAWTONIC_FS_TEST_DIR`
    /// names a folder on another volume (an exFAT disk image).
    #[test]
    fn writers_side_by_side_publish_whole_files_and_share_no_name() {
        let base = std::env::var_os("RAWTONIC_FS_TEST_DIR").map(std::path::PathBuf::from);
        let dir = match &base {
            Some(base) => tempfile::tempdir_in(base).unwrap(),
            None => tempfile::tempdir().unwrap(),
        };
        let folder = dir.path();
        let content = |writer: usize, file: usize| vec![(writer * 40 + file) as u8; 20_000];
        let shared = |file: usize| folder.join(format!("shared {file}.jpg"));
        let won: Vec<usize> = std::thread::scope(|scope| {
            let writers: Vec<_> = (0..6)
                .map(|writer| {
                    scope.spawn(move || {
                        let mut won = 0;
                        for file in 0..20 {
                            let own = folder.join(format!("{writer} {file}.jpg"));
                            let temp = temp_with(folder, &content(writer, file));
                            no_exclusive_rename_nor_links();
                            persist(temp, &own).unwrap();
                            let temp = temp_with(folder, &content(writer, file));
                            no_exclusive_rename_nor_links();
                            match persist(temp, &shared(file)) {
                                Ok(()) => won += 1,
                                Err(e) => assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}"),
                            }
                        }
                        won
                    })
                })
                .collect();
            writers.into_iter().map(|w| w.join().unwrap()).collect()
        });
        assert_eq!(won.iter().sum::<usize>(), 20, "{won:?}");
        for file in 0..20 {
            for writer in 0..6 {
                let own = fs::read(folder.join(format!("{writer} {file}.jpg"))).unwrap();
                assert_eq!(own, content(writer, file));
            }
            let one = fs::read(shared(file)).unwrap();
            assert!((0..6).any(|writer| one == content(writer, file)));
        }
        let names = entries(folder);
        let files = names.iter().filter(|name| !name.starts_with("._")).count();
        assert_eq!(files, 6 * 20 + 20, "{names:?}");
    }

    #[test]
    fn in_its_own_folder_a_volume_without_exclusive_rename_gets_a_checked_rename() {
        let unsupported = |file: NamedTempFile, _: &Path| {
            Err(PersistError {
                error: io::Error::from_raw_os_error(libc::ENOTSUP),
                file,
            })
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("DSC00001.ARW");
        let temp = temp_with(dir.path(), b"raw");
        persist_in_own_folder_with(temp, &path, unsupported).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"raw");
        let temp = temp_with(dir.path(), b"other");
        let error = persist_in_own_folder_with(temp, &path, unsupported).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"raw");
        assert_eq!(entries(dir.path()), ["DSC00001.ARW"]);
    }
}
