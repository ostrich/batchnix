//! Staged concatenation for explicit and wildcard sources.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use super::{
    Destination, Options, Request, Source, TransferMode, copy_files, decrypt, transfer,
    write_copy_count,
};
use crate::filesystem::{self, WildcardMode};
use crate::io::{Streams, terminal::OverwritePolicy};
use crate::shell::{ExecutionResult, Shell};

fn is_concat_target(source: &Source, target: &Path, target_exists: bool) -> io::Result<bool> {
    if source.null_device
        || !target_exists
        || !crate::platform::metadata::same_file(&source.path, target)?
    {
        return Ok(false);
    }
    // Staging permits same-name concatenation. Refuse an alias that would
    // otherwise hide a destructive overwrite of another name.
    if source.path.canonicalize()? != target.canonicalize()? {
        return Err(io::Error::other("The file cannot be copied onto itself."));
    }
    Ok(true)
}

pub(super) fn concatenate_wildcards(
    shell: &Shell,
    request: &Request,
    destination: &Destination,
    destination_mode: Option<TransferMode>,
    streams: &mut Streams,
) -> io::Result<Option<i32>> {
    let destination_mode =
        destination_mode.or_else(|| request.sources.last().and_then(|item| item.mode));
    for (index, operand) in request.sources.iter().enumerate() {
        let (prefix, _) = filesystem::parent_pattern(&operand.name);
        if !shell.paths.resolve_path(prefix)?.is_dir() {
            streams.write_stdout_line("The system cannot find the path specified.")?;
            return Ok(Some(1));
        }
        let primary = filesystem::expand_operand(&shell.paths, &operand.name, WildcardMode::Dos)?;
        let mut count = 0;
        for path in primary.into_iter().filter(|path| path.is_file()) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            streams.write_stdout_line(&format!("{prefix}{name}"))?;
            let target = destination.for_source(&path, request.options.use_short_names);
            if target.exists() && crate::platform::metadata::same_file(&path, &target)? {
                write_copy_count(streams, count)?;
                streams.write_stderr_line(
                    "The process cannot access the file because it is being used by another process.",
                )?;
                return Ok(Some(1));
            }
            let mut staged = match stage_concatenation(&target) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    write_copy_count(streams, count)?;
                    streams.write_stderr_line("The system cannot find the path specified.")?;
                    return Ok(Some(1));
                }
                Err(error) => return Err(error),
            };
            transfer(
                &mut File::open(&path)?,
                staged.as_file_mut(),
                operand.mode.unwrap_or(TransferMode::Ascii),
            )?;
            // Each later mask is applied to the primary filename using the
            // same substitution rules as a wildcard destination.
            for suffix in &request.sources[index + 1..] {
                let (prefix, mask) = filesystem::parent_pattern(&suffix.name);
                let mapped = filesystem::rename_wildcard(&name, mask);
                let display = format!("{prefix}{mapped}");
                streams.write_stdout_line(&display)?;
                let source = shell.paths.resolve_path(&display)?;
                if source.is_file() {
                    transfer(
                        &mut File::open(source)?,
                        staged.as_file_mut(),
                        suffix.mode.unwrap_or(TransferMode::Ascii),
                    )?;
                }
            }
            finish_concatenation(staged, &target, destination_mode, &request.options)?;
            count += 1;
        }
        if count != 0 {
            write_copy_count(streams, count)?;
            return Ok(Some(0));
        }
    }
    Ok(None)
}

pub(super) fn concatenate(
    shell: &mut Shell,
    sources: &[Source],
    destination: (&Destination, &str),
    destination_mode: Option<TransferMode>,
    options: &Options,
    first_missing: Option<(usize, &str)>,
    streams: &mut Streams,
) -> ExecutionResult {
    let (destination, destination_operand) = destination;
    let mut overwrite = OverwritePolicy::new(options.overwrite);
    let mut selected = None;
    for (index, source) in sources.iter().enumerate() {
        if first_missing.is_some_and(|(missing, _)| index >= missing) {
            break;
        }
        let discard = source.null_device && matches!(destination, Destination::Directory(_));
        if index != 0
            && source.starts_final_operand
            && !discard
            && !matches!(destination, Destination::File(_))
        {
            // Earlier operands were declined. The final operand now uses
            // the ordinary per-file copy path, including wildcard expansion.
            return copy_files(
                shell,
                &sources[index..],
                (destination, destination_operand),
                destination_mode,
                options,
                true,
                streams,
            );
        }
        let target = destination.for_source(&source.path, options.use_short_names);
        let exists = !discard && target.exists();
        let in_place = is_concat_target(source, &target, exists)?;
        streams.write_stdout_line(&source.display_path)?;
        if exists
            && !in_place
            && !overwrite.allows(streams, || {
                let shown = destination.display(destination_operand, &target);
                format!("Overwrite {shown}? (Yes/No/All): ")
            })?
        {
            continue;
        }
        selected = Some((index, target, in_place, discard));
        break;
    }
    let Some((start, destination_path, in_place, discard)) = selected else {
        if let Some((_, name)) = first_missing {
            streams.write_stdout_line(&format!("{name} "))?;
            write_copy_count(streams, 0)?;
            streams.write_stderr_line("The system cannot find the file specified.")?;
            return shell.complete_with_status(1);
        }
        write_copy_count(streams, 0)?;
        return shell.complete_with_status(0);
    };
    let sources = &sources[start..];
    if discard {
        for (index, source) in sources.iter().enumerate() {
            if index != 0 && !source.null_device {
                streams.write_stdout_line(&source.display_path)?;
            }
            source.transfer_to(&mut io::sink(), source.mode.unwrap_or(TransferMode::Ascii))?;
        }
        write_copy_count(streams, 1)?;
        return shell.complete_with_status(0);
    }
    let resumed_wildcard = start != 0 && sources[0].wildcard_continuation;
    let mut staged = match stage_concatenation(&destination_path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            write_copy_count(streams, 0)?;
            streams.write_stderr_line("The system cannot find the path specified.")?;
            return shell.complete_with_status(1);
        }
        Err(error) => return Err(error),
    };
    let destination_exists = destination_path.exists();
    // Resuming within an expanded wildcard switches the default transfer
    // mode for the remaining inputs. Explicit source modes still apply.
    for (index, source) in sources.iter().enumerate() {
        if index != 0 {
            if is_concat_target(source, &destination_path, destination_exists)? {
                continue;
            }
            streams.write_stdout_line(&source.display_path)?;
        }
        let default_mode = if resumed_wildcard || (index == 0 && in_place) {
            TransferMode::Binary
        } else {
            TransferMode::Ascii
        };
        let mode = source.mode.unwrap_or(default_mode);
        source.transfer_to(staged.as_file_mut(), mode)?;
    }
    finish_concatenation(staged, &destination_path, destination_mode, options)?;
    write_copy_count(streams, 1)?;
    shell.complete_with_status(0)
}

fn stage_concatenation(target: &Path) -> io::Result<tempfile::NamedTempFile> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut builder = tempfile::Builder::new();
    builder.prefix(".batchnix-copy-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    builder.tempfile_in(parent)
}

fn finish_concatenation(
    mut staged: tempfile::NamedTempFile,
    target: &Path,
    destination_mode: Option<TransferMode>,
    options: &Options,
) -> io::Result<()> {
    if destination_mode != Some(TransferMode::Binary) {
        staged.as_file_mut().write_all(&[0x1a])?;
    }
    if let Ok(metadata) = target.metadata() {
        staged.as_file().set_permissions(metadata.permissions())?;
    }
    staged.persist(target).map_err(|error| error.error)?;
    decrypt(target, options)
}
