//! Restartable data copies. Only incomplete file data lives in a checkpoint.
//! Streams, attributes and final installation use the ordinary staging path.

use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use super::{StagedFile, copy_interruptible, staged::parent};
use crate::platform::{
    interrupt::Cancellation,
    metadata::{FileIdentity, existing_entry, is_link},
};

// A short name leaves room for long destination filenames. The hash is only
// a lookup key. Never trust it as evidence that the saved data is current.
pub(crate) fn checkpoint_name(destination: &Path) -> String {
    let mut key = DefaultHasher::new();
    destination.file_name().hash(&mut key);
    format!(".batchnix-z-{:016x}", key.finish())
}

struct Checkpoint {
    directory: PathBuf,
    path: PathBuf,
    file: File,
    identity: FileIdentity,
}

impl Checkpoint {
    fn open(destination: &Path) -> io::Result<Self> {
        let parent = parent(destination);
        let directory = parent.join(checkpoint_name(destination));
        if existing_entry(&directory)?.is_none() {
            // Publish a nonempty directory so two starters cannot replace
            // each other's checkpoint. The temporary directory owns cleanup
            // only until that rename succeeds.
            let mut builder = tempfile::Builder::new();
            builder.prefix(".batchnix-init-");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(fs::Permissions::from_mode(0o700));
            }
            let mut stage = builder.tempdir_in(parent)?;
            let data = stage.path().join("data");
            let file = File::create_new(&data)?;
            let name = payload_name(destination, FileIdentity::from_file(&file)?);
            // Windows cannot rename the staging directory while a file
            // in it is still open. Reopen and lock it at the final path.
            drop(file);
            fs::rename(data, stage.path().join(name))?;
            fs::rename(stage.path(), &directory)?;
            stage.disable_cleanup(true);
        }

        let info = directory.symlink_metadata()?;
        if is_link(&info) || !info.is_dir() {
            return Err(invalid());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid has no arguments or preconditions.
            if info.uid() != unsafe { libc::geteuid() } || info.mode() & 0o077 != 0 {
                return Err(invalid());
            }
        }
        let mut entries = fs::read_dir(&directory)?;
        let entry = entries.next().ok_or_else(invalid)??;
        if entries.next().is_some() {
            return Err(invalid());
        }
        let path = entry.path();
        let info = path.symlink_metadata()?;
        if is_link(&info) || !info.is_file() {
            return Err(invalid());
        }
        let identity = FileIdentity::at(&path)?;
        if entry.file_name() != std::ffi::OsStr::new(&payload_name(destination, identity)) {
            return Err(invalid());
        }
        let file = File::options().read(true).write(true).open(&path)?;
        file.try_lock()
            .map_err(|_| io::Error::other("Restart file is in use"))?;
        let checkpoint = Self {
            directory,
            path,
            file,
            identity,
        };
        checkpoint.verify()?;
        Ok(checkpoint)
    }

    fn verify(&self) -> io::Result<()> {
        if FileIdentity::from_file(&self.file)? != self.identity
            || FileIdentity::at(&self.path)? != self.identity
            || !single_link(&self.file)?
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn resume(&mut self, input: &mut File, interrupt: Cancellation<'_>) -> io::Result<()> {
        let mut left = self.file.metadata()?.len();
        if left == 0 {
            return Ok(());
        }
        // Compare the saved prefix, even for a same-size source with the
        // same timestamp. Reuse only bytes actually present in both files.
        let mut source = vec![0; 128 * 1024];
        let mut saved = vec![0; source.len()];
        if left <= input.metadata()?.len() {
            while left != 0 {
                if interrupt.requested() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let count = left.min(source.len() as u64) as usize;
                input.read_exact(&mut source[..count])?;
                self.file.read_exact(&mut saved[..count])?;
                if source[..count] != saved[..count] {
                    break;
                }
                left -= count as u64;
            }
        }
        if left != 0 {
            self.verify()?;
            self.file.set_len(0)?;
            self.file.rewind()?;
            input.rewind()?;
        }
        Ok(())
    }
}

fn invalid() -> io::Error {
    io::Error::other("Invalid or replaced ROBOCOPY restart file")
}

// Bind the payload name to the file created inside the private directory.
// A replacement, including a link to another file, must not be truncated.
fn payload_name(destination: &Path, identity: FileIdentity) -> String {
    let mut key = DefaultHasher::new();
    identity.hash(&mut key);
    destination.file_name().hash(&mut key);
    format!("partial-{:016x}", key.finish())
}

#[cfg(unix)]
fn single_link(file: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    Ok(file.metadata()?.nlink() == 1)
}

#[cfg(windows)]
fn single_link(file: &File) -> io::Result<bool> {
    Ok(crate::platform::windows_fs::handle_info(file)?.nNumberOfLinks == 1)
}

pub(crate) fn copy_restartable<'a>(
    destination: &'a Path,
    input: &mut File,
    interrupt: Cancellation<'_>,
    gap_ms: u32,
) -> io::Result<StagedFile<'a>> {
    let original = input.metadata()?;
    let mut checkpoint = Checkpoint::open(destination)?;
    checkpoint.resume(input, interrupt)?;
    copy_interruptible(input, &mut checkpoint.file, interrupt, gap_ms)?;
    let current = input.metadata()?;
    if original.len() != current.len()
        || original.modified()? != current.modified()?
        || current.len() != checkpoint.file.metadata()?.len()
    {
        return Err(io::Error::other("Source changed during restartable copy"));
    }
    checkpoint.verify()?;
    let staged = StagedFile::adopt(destination, &checkpoint.path, checkpoint.file)?;
    // Never remove a nonempty checkpoint directory, even if someone added
    // an unexpected file while the transfer was running.
    fs::remove_dir(checkpoint.directory)?;
    Ok(staged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn resume_verifies_bytes_before_skipping_them() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let destination = root.path().join("copy");
        let source = root.path().join("source");
        fs::write(&source, b"abcdefgh")?;
        let mut saved = Checkpoint::open(&destination)?;
        saved.file.write_all(b"abcd")?;
        assert!(Checkpoint::open(&destination).is_err());
        drop(saved);

        let mut input = File::open(&source)?;
        let mut saved = Checkpoint::open(&destination)?;
        saved.resume(&mut input, Cancellation::disabled())?;
        assert_eq!(input.stream_position()?, 4);
        assert_eq!(saved.file.stream_position()?, 4);
        drop(saved);
        // Same size, different content. The retry must replace the prefix.
        fs::write(&source, b"abXXefgh")?;
        let mut input = File::open(&source)?;
        let staged = copy_restartable(&destination, &mut input, Cancellation::disabled(), 0)?;
        staged.install_with_attributes()?;
        assert_eq!(fs::read(destination)?, b"abXXefgh");
        assert_eq!(fs::read_dir(root.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn never_reuse_a_checkpoint_with_another_name_for_its_data() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let destination = root.path().join("copy");
        let saved = Checkpoint::open(&destination)?;
        let data = saved.path.clone();
        drop(saved);
        let unrelated = root.path().join("unrelated");
        fs::hard_link(&data, &unrelated)?;
        fs::write(&unrelated, b"untouched")?;
        assert!(Checkpoint::open(&destination).is_err());
        assert_eq!(fs::read(&unrelated)?, b"untouched");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn checkpoint_links_are_never_followed() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let destination = root.path().join("copy");
        let directory = root.path().join(checkpoint_name(&destination));
        let unrelated = tempfile::tempdir()?;
        fs::write(unrelated.path().join("data"), b"untouched")?;
        std::os::unix::fs::symlink(unrelated.path(), directory)?;
        assert!(Checkpoint::open(&destination).is_err());
        assert_eq!(fs::read(unrelated.path().join("data"))?, b"untouched");
        Ok(())
    }
}
