//! Apply one planned file action, including retry and optional source removal.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use super::options::{self, Move, Request};
use super::plan::{self, Entry, FileAction, check_path};
use crate::platform::interrupt::InterruptAccess;
use crate::platform::metadata::{self, FileIdentity, copy_times, same_file};
use crate::platform::transfer::{commit_staged, copy_interruptible, remove_moved_source};

pub(super) struct Outcome {
    pub(super) removal_error: Option<io::Error>,
}

pub(super) fn execute(
    file: &plan::File,
    action: FileAction,
    request: &Request,
    interrupt: InterruptAccess,
    log_path: Option<&Path>,
    mut report_retry: impl FnMut(io::Error) -> io::Result<()>,
) -> io::Result<Outcome> {
    if contains_log(&file.destination, log_path) {
        return Err(io::Error::other("Destination is the active ROBOCOPY log"));
    }
    let mut retries = 0;
    loop {
        match attempt(file, action, request, interrupt, log_path) {
            Ok(outcome) => return Ok(outcome),
            Err(error)
                if retries < request.retries && retryable(&error) && !interrupt.requested() =>
            {
                report_retry(error)?;
                wait(request.wait, interrupt);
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
    interrupt: InterruptAccess,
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
    #[cfg(windows)]
    let reset_archive = request.reset_archive && action == FileAction::Data;
    #[cfg(not(windows))]
    let reset_archive = false;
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
    // A copy can finish after its source pathname has been replaced. Capture
    // identity before transfer so source cleanup can verify the same entry.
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
            stage_data(file, input, &current, request, interrupt)?;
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
            #[cfg(windows)]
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

fn stage_data(
    file: &plan::File,
    input: &mut File,
    current: &Metadata,
    request: &Request,
    interrupt: InterruptAccess,
) -> io::Result<()> {
    let destination = &file.destination;
    // Stage output beside the destination so a failed data transfer preserves the old file.
    let mut staged = tempfile::NamedTempFile::new_in(destination.parent().unwrap())?;
    copy_interruptible(input, staged.as_file_mut(), interrupt)?;
    #[cfg(windows)]
    if !request.file_metadata.skip_streams {
        for (name, _) in metadata::alternate_streams(&file.source.path)? {
            let mut source_name = file.source.path.as_os_str().to_os_string();
            source_name.push(&name);
            let mut destination_name = staged.path().as_os_str().to_os_string();
            destination_name.push(&name);
            copy_interruptible(
                &mut File::open(source_name)?,
                &mut File::create(destination_name)?,
                interrupt,
            )?;
        }
    }

    // Staging creates a new inode. If attributes are excluded by /COPY, keep
    // the prior destination's attributes on the replacement when one exists.
    let attributes = if request.file_metadata.attributes {
        current
    } else {
        file.previous
            .as_ref()
            .map_or(current, |entry| &entry.metadata)
    };
    if request.file_metadata.times {
        copy_times(staged.path(), current)?;
    } else if let Some(previous) = &file.previous {
        copy_times(staged.path(), &previous.metadata)?;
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
    set_file_attributes(staged.path(), attributes, request)?;
    commit_staged(&mut staged, destination)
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
        set_file_attributes(&file.destination, &file.source.metadata, request)?;
    } else {
        #[cfg(windows)]
        if request.add_attributes != 0 || request.remove_attributes != 0 {
            set_file_attributes(&file.destination, &file.destination.metadata()?, request)?;
        }
    }
    Ok(())
}

fn set_file_attributes(path: &Path, metadata: &Metadata, request: &Request) -> io::Result<()> {
    #[cfg(windows)]
    return metadata::set_copy_attributes(
        path,
        metadata,
        request.add_attributes,
        request.remove_attributes,
    );
    #[cfg(unix)]
    {
        let _ = request;
        fs::set_permissions(path, metadata.permissions())
    }
}

pub(super) fn apply_directory_metadata(
    path: &Path,
    data: &Metadata,
    options: &options::Metadata,
) -> io::Result<()> {
    if options.times {
        copy_times(path, data)?;
    }
    if options.attributes {
        #[cfg(unix)]
        fs::set_permissions(path, data.permissions())?;
        #[cfg(windows)]
        metadata::set_copy_attributes(path, data, 0, 0)?;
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
    #[cfg(windows)]
    let readonly = !metadata::is_link(&actual) && actual.permissions().readonly();
    #[cfg(windows)]
    if readonly {
        crate::platform::transfer::clear_readonly(path)?;
    }
    let result = if metadata::is_directory_entry(&actual) {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    };
    #[cfg(windows)]
    if result.is_err() && readonly {
        fs::set_permissions(path, actual.permissions())?;
    }
    result
}

fn retryable(error: &io::Error) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};
        if error.raw_os_error().is_some_and(|code| {
            matches!(code as u32, ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
        }) {
            return true;
        }
    }
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted | io::ErrorKind::PermissionDenied
    )
}

fn wait(seconds: u64, interrupt: InterruptAccess) {
    let start = Instant::now();
    while let Some(left) = Duration::from_secs(seconds).checked_sub(start.elapsed()) {
        if interrupt.requested() {
            break;
        }
        thread::sleep(left.min(Duration::from_millis(100)));
    }
}
