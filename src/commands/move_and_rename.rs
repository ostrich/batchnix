//! MOVE and REN operands, destination selection, and file operations.

use std::fs;
use std::{io, path::Path};

use super::options::{is_switch, operands};
use crate::filesystem::{self, WildcardMode, rename_wildcard};
use crate::io::Streams;
use crate::io::terminal::OverwritePolicy;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::decode_argument_words;

const DUPLICATE_OR_MISSING: &str = "A duplicate file name exists, or the file\ncannot be found.";

pub(super) fn rename_files(
    shell: &mut Shell,
    invoked_name: &str,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let (source, destination, _) = transfer_operands(shell, invoked_name, argument_tail)?;
    if destination.contains(['/', '\\', ':']) {
        return Err(io::Error::other(
            "REN requires a simple destination filename",
        ));
    }
    let wildcard = filesystem::has_wildcards(&source);
    let sources = filesystem::expand_operand(&shell.paths, &source, WildcardMode::Dos)?;
    let mut found = false;
    let mut failed = false;
    for source in sources
        .into_iter()
        .filter(|path| !wildcard || !path.is_dir())
    {
        found = true;
        let name = rename_wildcard(
            &source.file_name().unwrap_or_default().to_string_lossy(),
            &destination,
        );
        let destination = source.with_file_name(name.trim_end_matches('.'));
        if destination.exists() && !same_path(&source, &destination)? {
            streams.write_stderr_line(DUPLICATE_OR_MISSING)?;
            failed = true;
        } else {
            fs::rename(&source, &destination)?;
        }
    }
    if !found {
        streams.write_stderr_line("The system cannot find the file specified.")?;
        failed = true;
    }
    shell.complete_with_status(i32::from(failed))
}

pub(super) fn move_files(
    shell: &mut Shell,
    invoked_name: &str,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let (source, destination, overwrite) = transfer_operands(shell, invoked_name, argument_tail)?;
    let wildcard = filesystem::has_wildcards(&source);
    if filesystem::has_wildcards(&destination) {
        streams.write_stderr_line(
            "The filename, directory name, or volume label syntax is incorrect.",
        )?;
        return shell.complete_with_status(1);
    }
    let mut sources = filesystem::expand_operand(&shell.paths, &source, WildcardMode::Dos)?;
    if wildcard {
        sources.retain(|path| !path.is_dir());
    }
    if sources.is_empty() {
        streams.write_stderr_line(if wildcard {
            DUPLICATE_OR_MISSING
        } else {
            "The system cannot find the file specified."
        })?;
        return shell.complete_with_status(1);
    }
    let destination_path = shell.paths.resolve_path(&destination)?;
    let destination_directory = destination_path.is_dir();
    if sources.len() > 1 && !destination_directory {
        streams.write_stderr_line("Cannot move multiple files to a single file.")?;
        return shell.complete_with_status(1);
    }
    let mut overwrite = OverwritePolicy::new(overwrite);
    let directories = sources[0].is_dir();
    let mut count = 0;
    let mut failed = false;
    for source in sources {
        let destination = if destination_directory {
            destination_path.join(source.file_name().unwrap_or_default())
        } else {
            destination_path.clone()
        };
        let in_place = destination.exists() && same_path(&source, &destination)?;
        if destination.exists()
            && !in_place
            && !overwrite.allows(streams, || {
                let shown = shell.paths.display_path(&destination);
                format!("Overwrite {shown}? (Yes/No/All): ")
            })?
        {
            continue;
        }
        if wildcard {
            streams.write_stdout_line(&shell.paths.display_path(&source))?;
        }
        let transfer = if !in_place
            && destination
                .metadata()
                .is_ok_and(|info| info.permissions().readonly())
        {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        } else {
            move_file(&source, &destination)
        };
        match transfer {
            Ok(()) => count += 1,
            Err(error) => {
                let message = match error.kind() {
                    io::ErrorKind::NotFound => {
                        "The system cannot find the path specified.".to_owned()
                    }
                    io::ErrorKind::PermissionDenied
                    | io::ErrorKind::DirectoryNotEmpty
                    | io::ErrorKind::AlreadyExists => "Access is denied.".to_owned(),
                    _ => error.to_string(),
                };
                streams.write_stderr_line(&message)?;
                failed = true;
            }
        }
    }
    if !directories || !failed {
        let unit = if directories { "dir" } else { "file" };
        let count = if directories { 1 } else { count };
        streams.write_stdout_line(&format!("{count:>9} {unit}(s) moved."))?;
    }
    shell.complete_with_status(i32::from(failed))
}

fn transfer_operands(
    shell: &Shell,
    invoked_name: &str,
    argument_tail: &str,
) -> io::Result<(String, String, bool)> {
    let mut overwrite = shell.in_batch();
    let mut paths = Vec::new();
    let mut mode = shell
        .env
        .get("COPYCMD")
        .map_or_else(Vec::new, |text| decode_argument_words(text));
    mode.extend(operands(argument_tail)?);
    for arg in mode {
        match arg.to_ascii_uppercase().as_str() {
            "/Y" => overwrite = true,
            "/-Y" => overwrite = false,
            _ if is_switch(&arg) => {
                return Err(io::Error::other(format!(
                    "Unsupported {invoked_name} option: {arg}"
                )));
            }
            _ => paths.push(arg),
        }
    }
    let Ok([source, destination]) = <[_; 2]>::try_from(paths) else {
        return Err(io::Error::other(format!(
            "{invoked_name} requires source and destination"
        )));
    };
    Ok((source, destination, overwrite))
}

fn same_path(source: &Path, destination: &Path) -> io::Result<bool> {
    Ok(source.canonicalize()? == destination.canonicalize()?)
}

fn move_file(source: &Path, destination: &Path) -> io::Result<()> {
    match fs::rename(source, destination) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices && source.is_file() => {
            fs::copy(source, destination)?;
            fs::remove_file(source)
        }
        result => result,
    }
}
