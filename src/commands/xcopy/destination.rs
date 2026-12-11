//! Destination creation and rollback of blocking file replacements.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::io::Streams;
use crate::platform::metadata::readonly;
use crate::shell::Shell;

pub(super) fn blocking_file(path: &Path) -> Option<fs::Permissions> {
    path.symlink_metadata()
        .ok()
        .filter(fs::Metadata::is_file)
        .map(|info| info.permissions())
}

fn is_writable_blocker(path: &Path) -> bool {
    blocking_file(path).is_some_and(|permissions| !readonly(&permissions))
}

pub(super) fn remove_unused_blockers(
    blockers: &[(PathBuf, PathBuf)],
    ignore_errors: bool,
) -> io::Result<()> {
    for (source, target) in blockers {
        // A successful transfer replaces the blocker with a directory. When
        // filters leave no transfers, stock removes the file without creating
        // the directory if the source subtree contained files.
        if is_writable_blocker(target)
            && source_tree_contains_file(source)?
            && let Err(error) = fs::remove_file(target)
            && !ignore_errors
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error);
        }
    }
    Ok(())
}

pub(super) fn source_tree_contains_file(root: &Path) -> io::Result<bool> {
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_file() || kind.is_symlink() && entry.path().is_file() {
                return Ok(true);
            }
            if kind.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok(false)
}

pub(super) struct DestinationDirectories<'a> {
    pub(super) root: &'a Path,
    pub(super) blocked: Vec<PathBuf>,
}

impl DestinationDirectories<'_> {
    pub(super) fn prepare(
        &mut self,
        shell: &Shell,
        directory: &Path,
        ignore_errors: bool,
        streams: &mut Streams,
    ) -> io::Result<bool> {
        if self.is_blocked(directory) {
            return Ok(false);
        }
        match self.create(directory) {
            Ok(()) => Ok(true),
            Err(error) => {
                let blocker = directory.ancestors().find(|ancestor| ancestor.is_file());
                if blocker.is_none() && !ignore_errors {
                    return Err(error);
                }
                self.report_blocked(shell, blocker.unwrap_or(directory), streams)?;
                Ok(false)
            }
        }
    }

    pub(super) fn is_blocked(&self, path: &Path) -> bool {
        self.blocked.iter().any(|blocked| path.starts_with(blocked))
    }

    pub(super) fn report_blocked(
        &mut self,
        shell: &Shell,
        path: &Path,
        streams: &mut Streams,
    ) -> io::Result<()> {
        streams.write_stderr_line("Access denied")?;
        streams.write_stderr_line(&format!(
            "Unable to create directory - {}",
            shell.paths.display_path(path)
        ))?;
        self.blocked.push(path.to_owned());
        Ok(())
    }

    fn create(&self, directory: &Path) -> io::Result<()> {
        let error = match fs::create_dir_all(directory) {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        let Some(blocker) = directory
            .ancestors()
            .take_while(|path| *path != self.root && path.starts_with(self.root))
            .find(|path| is_writable_blocker(path))
        else {
            return Err(error);
        };
        replace_blocking_file(blocker, directory)
    }
}

fn replace_blocking_file(blocker: &Path, directory: &Path) -> io::Result<()> {
    let parent = blocker
        .parent()
        .ok_or_else(|| io::Error::other("Missing XCOPY destination parent"))?;
    let staging = tempfile::tempdir_in(parent)?;
    let backup = staging.path().join("original");
    let replacement = staging.path().join("directory");
    let remainder = directory
        .strip_prefix(blocker)
        .expect("directory is below its blocker");
    fs::create_dir_all(replacement.join(remainder))?;
    // Prepare the replacement tree before moving the blocker. If installation
    // fails, restore the original file or keep the backup for recovery.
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
