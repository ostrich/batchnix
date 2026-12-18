//! Destination creation and rollback of blocking file replacements.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::io::Streams;
use crate::platform::metadata::{mark_archived, readonly};
use crate::shell::Shell;

pub(super) fn blocking_file(path: &Path) -> Option<fs::Metadata> {
    path.symlink_metadata().ok().filter(fs::Metadata::is_file)
}

fn is_writable_blocker(path: &Path) -> bool {
    blocking_file(path).is_some_and(|info| !readonly(path, &info))
}

pub(super) fn remove_unused_blockers(
    blockers: &[(PathBuf, PathBuf)],
    ignore_errors: bool,
) -> io::Result<()> {
    for (source, target) in blockers {
        // A file at the destination can block creation of a directory.
        // If the source tree contains files but the filters skip them all,
        // Windows XCOPY still removes the blocking file. It leaves the
        // directory uncreated because there is nothing to put in it.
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
        // XCOPY sets the archive bit on directories it creates. Do
        // not alter the metadata of a directory that already existed.
        let error = match fs::create_dir(directory) {
            Ok(()) => {
                if let Ok(info) = directory.symlink_metadata()
                    && info.is_dir()
                {
                    mark_archived(directory, &info);
                }
                return Ok(());
            }
            Err(_) if directory.is_dir() => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return fs::create_dir_all(directory);
            }
            Err(error) => error,
        };
        let Some(blocker) = directory
            .ancestors()
            .take_while(|path| *path != self.root && path.starts_with(self.root))
            .find(|path| is_writable_blocker(path))
        else {
            return Err(error);
        };
        crate::platform::transfer::replace_blocking_file(blocker, directory)
    }
}
