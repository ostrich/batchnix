//! Apply one planned file action, including retry and optional source removal.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::Path;
use std::time::Duration;

use super::options::{self, Move, Request};
use super::plan::{self, Entry, FileAction, check_path};
use crate::platform::interrupt::Cancellation;
use crate::platform::metadata::{self, FileIdentity, copy_times, same_file};
use crate::platform::transfer::{StagedFile, copy_interruptible, remove_moved_source};

pub(super) enum Notice {
    Retry(io::Error),
    LowSpace,
    Resumed,
}

pub(super) struct Outcome {
    pub(super) removal_error: Option<io::Error>,
}

pub(super) fn execute(
    file: &plan::File,
    action: FileAction,
    request: &Request,
    interrupt: Cancellation<'_>,
    log_path: Option<&Path>,
    mut report: impl FnMut(Notice) -> io::Result<()>,
) -> io::Result<Outcome> {
    if contains_log(&file.destination, log_path) {
        return Err(io::Error::other("Destination is the active ROBOCOPY log"));
    }
    let mut retries = 0;
    loop {
        if request.flag("/PF") {
            request.wait_for_hours(interrupt)?;
        }
        if let Some(floor) = request.floor
            && action == FileAction::Data
        {
            let parent = file.destination.parent().unwrap();
            check_path(parent)?;
            floor.wait(parent, file.source.len(), interrupt, &mut report)?;
        }
        match attempt(file, action, request, interrupt, log_path) {
            Ok(outcome) => return Ok(outcome),
            Err(error)
                if retries < request.retries && retryable(&error) && !interrupt.requested() =>
            {
                report(Notice::Retry(error))?;
                interrupt.wait(Duration::from_secs(request.wait))?;
                retries += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

fn attempt(
    file: &plan::File,
    action: FileAction,
    request: &Request,
    interrupt: Cancellation<'_>,
    log_path: Option<&Path>,
) -> io::Result<Outcome> {
    if interrupt.requested() {
        return Err(io::ErrorKind::Interrupted.into());
    }

    let source = &file.source;
    let destination = &file.destination;
    check_path(destination)?;
    if !source.is_link() {
        check_path(&source.path)?;
    } else {
        check_path(source.path.parent().unwrap())?;
    }
    if file.previous.is_some() && !source.is_link() && same_file(&source.path, destination)? {
        return Err(io::Error::other(
            "Source and destination identify the same file",
        ));
    }

    let moving = request.moving != Move::None;
    let reset_archive = request.reset_archive && action == FileAction::Data;
    let mut input = if action == FileAction::Data {
        if !source.metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Source is not a regular file",
            ));
        }
        Some(File::open(&source.path)?)
    } else {
        None
    };
    // Another process could replace the source file while we copy it.
    // Remember which file we opened so /MOV won't delete its replacement.
    let source_identity = if moving || reset_archive {
        Some(match input.as_ref() {
            Some(file) => FileIdentity::from_file(file)?,
            None => FileIdentity::at(&source.path)?,
        })
    } else {
        None
    };

    match action {
        FileAction::Data => {
            let input = input.as_mut().unwrap();
            let current = input.metadata()?;
            copy_data(file, input, &current, request, interrupt)?;
        }
        FileAction::EmptyFile => {
            if file.previous.is_none() {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(destination)?;
            }
            apply_file_metadata(file, request)?;
        }
        FileAction::Metadata => apply_file_metadata(file, request)?,
        FileAction::Link => {
            if !request.flag("/SL") {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Source link requires /SL or exclusion",
                ));
            }
            crate::platform::transfer::copy_link(&source.path, destination)?;
        }
    }

    let finish_source = || -> io::Result<()> {
        if let Some(identity) = source_identity
            && !interrupt.requested()
            && !contains_log(&source.path, log_path)
        {
            check_path(source.path.parent().unwrap())?;
            if reset_archive {
                if FileIdentity::at(&source.path)? != identity {
                    return Err(io::Error::other("Source was replaced during copy"));
                }
                metadata::clear_archive(&source.path)?;
            }
            if moving {
                remove_moved_source(&source.path, identity)?;
            }
        }
        Ok(())
    };
    Ok(Outcome {
        removal_error: finish_source().err(),
    })
}

fn copy_data(
    file: &plan::File,
    input: &mut File,
    current: &Metadata,
    request: &Request,
    interrupt: Cancellation<'_>,
) -> io::Result<()> {
    let destination = &file.destination;
    #[cfg(windows)]
    let streams = if request.file_metadata.skip_streams {
        Vec::new()
    } else {
        metadata::alternate_streams(&file.source.path)?
    };
    // A new, ordinary Windows file can be written under an exclusive
    // handle. Extra streams and ACLs need additional opens by name, so
    // those copies and all replacements still use a temporary file.
    #[cfg(windows)]
    if file.previous.is_none()
        && !request.flag("/Z")
        && streams.is_empty()
        && !request.file_metadata.security
        && request.add_attributes == 0
        && request.remove_attributes == 0
        && request.file_metadata.attributes
        && metadata::dos_attributes(&file.source.path, current) == metadata::ARCHIVE
        && let Some(mut output) = crate::platform::windows_fs::NewFile::reserve(destination)?
    {
        copy_interruptible(input, output.file(), interrupt, request.gap_ms.unwrap_or(0))?;
        if request.file_metadata.times {
            metadata::set_times(output.file(), current)?;
        }
        // The open handle pins the leaf. Recheck its ancestors before
        // making the completed copy available to readers.
        check_path(destination.parent().unwrap())?;
        if interrupt.requested() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match output.commit() {
            // Older filesystems may not support clearing delete-on-close.
            // The handle has closed and discarded the copy. Retry through
            // the normal staging path using the same open source.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
                ) =>
            {
                use std::io::Seek;
                input.rewind()?;
            }
            result => return result,
        }
    }

    // Stage output beside the destination so a failed data transfer preserves the old file.
    let gap = request.gap_ms.unwrap_or(0);
    let staged = if request.flag("/Z") {
        crate::platform::transfer::copy_restartable(destination, input, interrupt, gap)?
    } else {
        let mut staged = StagedFile::ordinary(destination)?;
        copy_interruptible(input, staged.as_file_mut(), interrupt, gap)?;
        staged
    };
    #[cfg(windows)]
    for (name, _) in streams {
        let mut source_name = file.source.path.as_os_str().to_os_string();
        source_name.push(&name);
        let mut destination_name = staged.path().as_os_str().to_os_string();
        destination_name.push(&name);
        copy_interruptible(
            &mut File::open(source_name)?,
            &mut File::create(destination_name)?,
            interrupt,
            request.gap_ms.unwrap_or(0),
        )?;
    }

    // We replace the destination with a temporary file. If /COPY omits
    // attributes, give that file the old destination's attributes before
    // renaming it into place.
    if request.file_metadata.times {
        metadata::set_times(staged.as_file(), current)?;
    } else if let Some(previous) = &file.previous {
        metadata::set_times(staged.as_file(), &previous.metadata)?;
    }
    #[cfg(windows)]
    {
        if request.file_metadata.security {
            crate::platform::windows_fs::copy_dacl(&file.source.path, staged.path())?;
        } else if file.previous.is_some() {
            crate::platform::windows_fs::copy_dacl(destination, staged.path())?;
        }
    }
    if interrupt.requested() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    check_path(destination)?;
    if request.file_metadata.attributes {
        set_file_attributes(staged.path(), &file.source.path, current, request)?;
    } else if let Some(previous) = &file.previous {
        set_file_attributes(staged.path(), destination, &previous.metadata, request)?;
    } else if request.add_attributes != 0 || request.remove_attributes != 0 {
        set_file_attributes(
            staged.path(),
            staged.path(),
            &staged.as_file().metadata()?,
            request,
        )?;
    }
    staged.install_with_attributes()
}

fn apply_file_metadata(file: &plan::File, request: &Request) -> io::Result<()> {
    if request.file_metadata.times {
        copy_times(&file.destination, &file.source.metadata)?;
    }
    #[cfg(windows)]
    if request.file_metadata.security {
        crate::platform::windows_fs::copy_dacl(&file.source.path, &file.destination)?;
    }
    if request.file_metadata.attributes {
        set_file_attributes(
            &file.destination,
            &file.source.path,
            &file.source.metadata,
            request,
        )?;
    } else if request.add_attributes != 0 || request.remove_attributes != 0 {
        set_file_attributes(
            &file.destination,
            &file.destination,
            &file.destination.metadata()?,
            request,
        )?;
    }
    Ok(())
}

fn set_file_attributes(
    path: &Path,
    source: &Path,
    metadata: &Metadata,
    request: &Request,
) -> io::Result<()> {
    metadata::set_copy_attributes(
        path,
        source,
        metadata,
        request.add_attributes,
        request.remove_attributes,
    )
}

pub(super) fn apply_directory_metadata(
    path: &Path,
    source: &Path,
    data: &Metadata,
    options: &options::Metadata,
) -> io::Result<()> {
    if options.extended {
        metadata::copy_directory_eas(source, path);
    }
    if options.times {
        copy_times(path, data)?;
    }
    if options.attributes {
        metadata::set_copy_attributes(path, source, data, 0, 0)?;
    }
    Ok(())
}

pub(super) fn contains_log(path: &Path, log_path: Option<&Path>) -> bool {
    log_path.is_some_and(|log| path.canonicalize().is_ok_and(|path| log.starts_with(path)))
}

pub(super) fn remove_entry(entry: &Entry) -> io::Result<()> {
    let path = &entry.path;
    check_path(path.parent().unwrap())?;
    let actual = fs::symlink_metadata(path)?;
    if metadata::is_directory_entry(&actual) != metadata::is_directory_entry(&entry.metadata)
        || metadata::is_link(&actual) != entry.is_link()
    {
        return Err(io::Error::other("Entry type changed during copy"));
    }
    crate::platform::transfer::with_writable_entry(path, Some(&actual), || {
        if metadata::is_directory_entry(&actual) {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        }
    })
}

fn retryable(error: &io::Error) -> bool {
    crate::platform::transfer::sharing_violation(error)
        || matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::PermissionDenied
        )
}
