//! Cross-volume MOVE. Publish a complete tree before unlinking any original.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{copy_link, remove_moved_source, staged};
use crate::platform::interrupt::Cancellation;
use crate::platform::metadata::{self, FileIdentity, existing_entry, is_link};

// Joining an empty path appends a slash, which would follow a replacement
// symlink even when using symlink_metadata on the root.
fn at(root: &Path, relative: &Path) -> PathBuf {
    if relative.as_os_str().is_empty() {
        root.to_owned()
    } else {
        root.join(relative)
    }
}

struct Entry {
    relative: PathBuf,
    original: FileIdentity,
    copy: FileIdentity,
    directory: bool,
    size: u64,
    modified: SystemTime,
    // Timestamp precision can differ between the two filesystems.
    copied_modified: Option<SystemTime>,
}

impl Entry {
    fn verify(&self, source: &Path, destination: &Path, cleanup: bool) -> io::Result<()> {
        let path = at(source, &self.relative);
        let info = path.symlink_metadata()?;
        let copy = at(destination, &self.relative);
        if let Some(expected) = self.copied_modified {
            let copied = copy.symlink_metadata()?;
            if copied.len() != self.size || copied.modified()? != expected {
                return Err(io::Error::other("Destination file changed during MOVE"));
            }
        }
        // Removing children changes their parent's modification time.
        if self.original != FileIdentity::at(&path)?
            || self.copy != FileIdentity::at(&copy)?
            || (!(cleanup && self.directory)
                && (self.size != info.len() || self.modified != info.modified()?))
        {
            return Err(io::Error::other("Directory tree changed during MOVE"));
        }
        Ok(())
    }
}

pub(super) fn move_tree(
    source: &Path,
    destination: &Path,
    identity: FileIdentity,
    interrupt: Cancellation<'_>,
) -> io::Result<()> {
    let parent = staged::parent(destination);
    if parent.canonicalize()?.starts_with(source.canonicalize()?) {
        return Err(io::Error::other("Cannot move a directory into itself"));
    }
    require_absent(destination)?;
    let stage = tempfile::tempdir_in(parent)?;
    let tree = stage.path().join("tree");
    let mut pending = vec![PathBuf::new()];
    let mut entries = Vec::new();
    let mut directories = HashSet::new();
    let mut files = HashMap::new();

    // Parents precede children. Reverse the order for setting directory
    // times and later for removing the now-empty source directories.
    while let Some(relative) = pending.pop() {
        check(interrupt)?;
        let from = at(source, &relative);
        let to = at(&tree, &relative);
        let info = from.symlink_metadata()?;
        let original = FileIdentity::at(&from)?;
        if !identity.same_volume(original)
            || (relative.as_os_str().is_empty() && original != identity)
        {
            return Err(io::Error::other(
                "Source changed or contains a mounted volume",
            ));
        }
        let directory = !is_link(&info) && info.is_dir();
        if is_link(&info) {
            copy_link(&from, &to)?;
        } else if directory {
            if !directories.insert(original) {
                return Err(io::Error::other("Repeated directory in MOVE source"));
            }
            fs::create_dir(&to)?;
            for child in fs::read_dir(&from)? {
                pending.push(relative.join(child?.file_name()));
            }
        } else if info.is_file() {
            if let Some(first) = files.get(&original) {
                fs::hard_link(first, &to)?;
            } else {
                super::copy_for_move(&from, &to, fs::File::create_new(&to)?, original, interrupt)?;
                restore(&from, &to, &info)?;
                files.insert(original, to.clone());
            }
        } else {
            return Err(io::Error::other("Cannot move special files across volumes"));
        }
        entries.push(Entry {
            relative,
            original,
            copy: FileIdentity::at(&to)?,
            directory,
            size: info.len(),
            modified: info.modified()?,
            copied_modified: if info.is_file() && !is_link(&info) {
                Some(to.symlink_metadata()?.modified()?)
            } else {
                None
            },
        });
    }

    for entry in entries.iter().rev() {
        check(interrupt)?;
        entry.verify(source, &tree, false)?;
        if entry.directory {
            let from = at(source, &entry.relative);
            restore(
                &from,
                &at(&tree, &entry.relative),
                &from.symlink_metadata()?,
            )?;
        }
    }
    require_absent(destination)?;
    fs::rename(&tree, destination)?;

    // Never recursively delete the original. A newly added or replaced
    // entry must survive even if that leaves a partially emptied source.
    for entry in entries.iter().rev() {
        check(interrupt)?;
        entry.verify(source, destination, true)?;
        let path = at(source, &entry.relative);
        if entry.directory {
            fs::remove_dir(path)?;
        } else {
            remove_moved_source(&path, entry.original)?;
        }
    }
    Ok(())
}

fn require_absent(path: &Path) -> io::Result<()> {
    if existing_entry(path)?.is_some() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(())
}

fn check(interrupt: Cancellation<'_>) -> io::Result<()> {
    if interrupt.requested() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

fn restore(_from: &Path, to: &Path, info: &fs::Metadata) -> io::Result<()> {
    metadata::copy_times(to, info)?;
    #[cfg(unix)]
    metadata::copy_stored(_from, to, 0, 0)?;
    fs::set_permissions(to, info.permissions())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_checks_the_published_copy_even_if_the_name_has_not_changed() -> io::Result<()> {
        let source = tempfile::tempdir()?;
        let target = tempfile::tempdir()?;
        let from = source.path().join("data");
        let to = target.path().join("data");
        fs::write(&from, b"original")?;
        fs::copy(&from, &to)?;
        let entry = Entry {
            relative: "data".into(),
            original: FileIdentity::at(&from)?,
            copy: FileIdentity::at(&to)?,
            directory: false,
            size: from.metadata()?.len(),
            modified: from.metadata()?.modified()?,
            copied_modified: Some(to.metadata()?.modified()?),
        };
        entry.verify(source.path(), target.path(), true)?;
        fs::write(&to, b"changed")?;
        assert!(entry.verify(source.path(), target.path(), true).is_err());
        assert_eq!(fs::read(from)?, b"original");
        Ok(())
    }
}
