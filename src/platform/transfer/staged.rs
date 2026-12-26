//! Prepare replacements on the destination filesystem before publishing them.

#[cfg(windows)]
use super::clear_readonly;
use std::{fs, io, path::Path};

pub(super) fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub(crate) struct StagedFile<'a> {
    destination: &'a Path,
    file: tempfile::NamedTempFile,
}

impl<'a> StagedFile<'a> {
    pub(crate) fn new(destination: &'a Path) -> io::Result<Self> {
        Ok(Self {
            destination,
            file: tempfile::NamedTempFile::new_in(parent(destination))?,
        })
    }

    /// COPY creates ordinary output subject to the user's umask.
    pub(crate) fn ordinary(destination: &'a Path) -> io::Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix(".batchnix-copy-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o666));
        }
        Ok(Self {
            destination,
            file: builder.tempfile_in(parent(destination))?,
        })
    }

    /// Move a verified, complete checkpoint into ordinary staging. Never
    /// leave partially applied metadata behind for a future data retry.
    pub(super) fn adopt(destination: &'a Path, path: &Path, file: fs::File) -> io::Result<Self> {
        let temporary = tempfile::NamedTempFile::new_in(parent(destination))?.into_temp_path();
        fs::rename(path, &temporary)?;
        Ok(Self {
            destination,
            file: tempfile::NamedTempFile::from_parts(file, temporary),
        })
    }

    pub(crate) fn path(&self) -> &Path {
        self.file.path()
    }
    pub(crate) fn as_file(&self) -> &fs::File {
        self.file.as_file()
    }
    pub(crate) fn as_file_mut(&mut self) -> &mut fs::File {
        self.file.as_file_mut()
    }

    pub(crate) fn install(self) -> io::Result<()> {
        self.file
            .persist(self.destination)
            .map_err(|error| error.error)?;
        Ok(())
    }

    /// Use rename here because `NamedTempFile::persist` can reset the
    /// Windows attributes we just set on the temporary file.
    pub(crate) fn install_with_attributes(self) -> io::Result<()> {
        let Self {
            destination,
            file: mut staged,
        } = self;
        #[cfg(windows)]
        let entry = crate::platform::metadata::existing_entry(destination)?;
        #[cfg(unix)]
        let entry = None;
        match super::with_writable_entry(destination, entry.as_ref(), || {
            fs::rename(staged.path(), destination)
        }) {
            Ok(()) => {
                staged.disable_cleanup(true);
                Ok(())
            }
            Err(error) => {
                #[cfg(windows)]
                clear_readonly(staged.path())?;
                Err(error)
            }
        }
    }
}

pub(crate) fn replace_blocking_file(blocker: &Path, directory: &Path) -> io::Result<()> {
    let staging = tempfile::tempdir_in(parent(blocker))?;
    let backup = staging.path().join("original");
    let replacement = staging.path().join("directory");
    let remainder = directory
        .strip_prefix(blocker)
        .expect("directory is below its blocker");
    fs::create_dir_all(replacement.join(remainder))?;
    // Build the directory tree before moving the file that's in its way.
    // If we can't install the tree, put the file back. If another entry
    // has taken its place, keep the backup so the user can recover it.
    fs::rename(blocker, &backup)?;
    if let Err(error) = fs::rename(replacement, blocker) {
        if let Err(restore_error) = fs::hard_link(&backup, blocker) {
            let saved = staging.keep().join("original");
            return Err(io::Error::other(format!(
                "{error}; could not restore {}: {restore_error}",
                saved.display()
            )));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abandoned_and_failed_stages_leave_no_debris() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let target = root.path().join("target");
        fs::create_dir(&target)?;
        drop(StagedFile::ordinary(&target)?);
        assert!(StagedFile::new(&target)?.install_with_attributes().is_err());
        assert!(target.is_dir());
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }
}
