//! RD directory selection, confirmation, and removal.

use std::path::Path;
use std::{fs, io};

use super::compact::{self, Argument};
use crate::filesystem::{self, WildcardMode};
use crate::io::{Streams, terminal::confirm};
use crate::platform::{links, metadata};
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::ArgumentTail;

pub(super) fn run(
    shell: &mut Shell,
    arguments: ArgumentTail<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    let result = parse(arguments).and_then(|request| remove(shell, streams, &request));
    match result {
        Ok(failed) => {
            shell.set_command_status(i32::from(failed));
            Ok(crate::shell::ControlFlow::Continue)
        }
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Err(error),
        Err(error) => {
            let message = match error.kind() {
                io::ErrorKind::DirectoryNotEmpty => "The directory is not empty.".to_owned(),
                _ => error.to_string(),
            };
            streams.write_stderr_line(&message)?;
            shell.set_command_status(1);
            Ok(crate::shell::ControlFlow::Continue)
        }
    }
}

struct Request {
    tree: bool,
    quiet: bool,
    paths: Vec<String>,
}

fn parse(arguments: ArgumentTail<'_>) -> io::Result<Request> {
    let mut tree = false;
    let mut quiet = false;
    let mut paths = Vec::new();
    for part in compact::required(arguments)? {
        let arg = part.decode();
        if let Argument::Operand(_) = part {
            paths.push(arg);
            continue;
        }
        match arg.to_ascii_uppercase().as_str() {
            "/S" => tree = true,
            "/Q" => quiet = true,
            _ => {
                return Err(io::Error::other(format!(
                    "Invalid switch - \"{}\".",
                    &arg[1..]
                )));
            }
        }
    }
    if paths.is_empty() {
        return Err(io::Error::other("Missing path"));
    }
    Ok(Request { tree, quiet, paths })
}

fn remove(shell: &Shell, streams: &mut Streams, request: &Request) -> io::Result<bool> {
    let mut failed = false;
    let current = shell.paths.host_working_dir().canonicalize()?;
    for arg in &request.paths {
        if filesystem::has_wildcards(arg) {
            streams.write_stderr_line(
                "The filename, directory name, or volume label syntax is incorrect.",
            )?;
            failed = true;
            continue;
        }
        if request.tree
            && !request.quiet
            && !confirm(streams, &format!("{arg}, Are you sure (Y/N)? "))?
        {
            continue;
        }
        let mut candidates = filesystem::expand_operand(&shell.paths, arg, WildcardMode::Dos)?;
        if candidates.is_empty()
            && let Ok(path) = shell.paths.resolve_path(arg)
            && path
                .symlink_metadata()
                .is_ok_and(|entry| metadata::is_directory_entry(&entry))
        {
            candidates.push(path);
        }
        if candidates.is_empty() {
            streams.write_stderr_line("The system cannot find the file specified.")?;
            failed = true;
        }
        for path in candidates {
            let path = path.components().collect::<std::path::PathBuf>();
            let dir_link = path.symlink_metadata().is_ok_and(|entry| {
                metadata::is_link(&entry)
                    && (metadata::is_directory_entry(&entry) || (cfg!(unix) && path.is_dir()))
            });
            let result = if dir_link {
                links::remove_directory_link(&path)
            } else if !path.is_dir() {
                Err(io::Error::from(io::ErrorKind::NotADirectory))
            } else if request.tree && current.starts_with(path.canonicalize()?) {
                let locked = clear_current_branch(&path, &current)?;
                if let Some(locked) = locked {
                    streams.write_stderr_line(&format!(
                        "{} - The process cannot access the file because it is being used by another process.",
                        shell.paths.display_path(&locked)
                    ))?;
                    failed = true;
                }
                continue;
            } else if request.tree {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_dir(&path)
            };
            if let Err(error) = result {
                let message = match error.kind() {
                    io::ErrorKind::DirectoryNotEmpty => "The directory is not empty.".into(),
                    io::ErrorKind::NotADirectory => "The directory name is invalid.".into(),
                    _ => error.to_string(),
                };
                streams.write_stderr_line(&message)?;
                failed = true;
            }
        }
    }
    Ok(failed)
}

fn clear_current_branch(path: &Path, current: &Path) -> io::Result<Option<std::path::PathBuf>> {
    let mut locked = (path.canonicalize()? == current).then(|| path.to_owned());
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if current.starts_with(path.canonicalize()?) {
                locked = clear_current_branch(&path, current)?;
            } else {
                fs::remove_dir_all(&path)?;
            }
        } else {
            #[cfg(windows)]
            crate::platform::transfer::with_writable_entry(
                &path,
                Some(&entry.metadata()?),
                || fs::remove_file(&path),
            )?;
            #[cfg(unix)]
            fs::remove_file(&path)?;
        }
    }
    Ok(locked)
}
