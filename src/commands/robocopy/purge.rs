//! Remove entries found only at the destination and handle cases where
//! one side has a file and the other has a directory with the same name.

use std::{fs, io};

use super::{
    EXTRA, Executor, FAILED,
    plan::{self, Class, Entry, check_path},
    transfer,
};

impl Executor<'_, '_> {
    pub(super) fn resolve_conflict(&mut self, conflict: &plan::Conflict) -> io::Result<bool> {
        if self.interrupt.requested() {
            return Ok(false);
        }
        self.report.mismatch(&conflict.source)?;
        if !self.listing()
            && transfer::contains_log(&conflict.destination.path, self.report.log_path())
        {
            self.failure(
                &conflict.destination.path,
                &io::Error::other("Directory contains the active ROBOCOPY log"),
            )?;
            return Ok(false);
        }
        if conflict.destination.metadata.is_dir() {
            let entries = check_path(&conflict.destination.path)
                .and_then(|()| plan::entries(&conflict.destination.path, self.interrupt));
            match entries {
                Ok(entries) => {
                    for child in entries.values() {
                        self.extra(child, true)?;
                    }
                }
                Err(error) => {
                    self.failure(&conflict.destination.path, &error)?;
                    return Ok(false);
                }
            }
            self.status |= EXTRA;
            if !self.listing()
                && !self.interrupt.requested()
                && let Err(error) = transfer::remove_entry(&conflict.destination)
            {
                self.failure(&conflict.destination.path, &error)?;
                return Ok(false);
            }
        } else {
            self.extra(&conflict.destination, true)?;
        }
        Ok(!self.interrupt.requested()
            && (self.listing()
                || fs::symlink_metadata(&conflict.destination.path)
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)))
    }

    pub(super) fn extra(&mut self, entry: &Entry, replacing: bool) -> io::Result<()> {
        if self.interrupt.requested() {
            self.status |= FAILED;
            return Ok(());
        }
        if self.request.flag("/256")
            && let Err(error) = super::names::check_length(&entry.path, entry.metadata.is_dir())
        {
            return self.failure(&entry.path, &error);
        }
        self.status |= EXTRA;
        let log_len = self.report.log_initial_len(&entry.path);
        if entry.metadata.is_dir() {
            self.report.directories.extras += 1;
        } else {
            self.report.files.extras += 1;
            self.report.bytes.extras += log_len.unwrap_or_else(|| entry.len());
        }
        if self.request.flag("/XX") && !replacing {
            return Ok(());
        }
        if entry.metadata.is_dir() {
            if self.request.purge || !self.request.flag("/NDL") {
                self.report.extra_directory(&entry.path)?;
            }
            if self.request.purge && !entry.is_link() {
                // Once Windows ROBOCOPY selects a destination-only directory
                // for deletion, /XF and /XD no longer protect its children.
                // See review.purge-mirror in the Windows tests.
                // Walk the tree ourselves so we can check for links and Ctrl+C
                // before removing each entry. Remove the parent last.
                let entries = check_path(&entry.path)
                    .and_then(|()| plan::entries(&entry.path, self.interrupt));
                match entries {
                    Ok(entries) => {
                        // Stock lists files before traversing extra directories.
                        for child in entries
                            .values()
                            .filter(|e| !e.metadata.is_dir())
                            .chain(entries.values().filter(|e| e.metadata.is_dir()))
                        {
                            if self.interrupt.requested() {
                                break;
                            }
                            self.extra(child, replacing)?;
                        }
                    }
                    Err(error) => return self.failure(&entry.path, &error),
                }
            }
        } else {
            self.report.file(self.request, Class::Extra, entry)?;
        }
        if self.request.purge && !self.listing() && !self.interrupt.requested() {
            if log_len.is_some() {
                // Windows reports its open log as locked but doesn't count
                // that as a failed transfer in the exit code.
                self.report.log_delete_blocked(&entry.path)?;
            } else if !transfer::contains_log(&entry.path, self.report.log_path())
                && let Err(error) = transfer::remove_entry(entry)
            {
                self.failure(&entry.path, &error)?;
            }
        }
        Ok(())
    }
}
