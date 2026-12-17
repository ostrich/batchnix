//! DEL file selection, confirmation, and removal.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::compact::{self, Argument};
use crate::filesystem::{
    Directory, Wildcard, WildcardMode, attribute_match, parent_pattern, walk_filtered,
};
use crate::io::Streams;
use crate::io::terminal::confirm;
use crate::platform::metadata::{READONLY, dos_attributes};
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::ArgumentTail;

pub(super) fn run(
    shell: &mut Shell,
    arguments: ArgumentTail<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    let request = parse(arguments)?;
    match remove(shell, streams, &request)? {
        DeleteOutcome::Finished => shell.succeed_preserving_errorlevel(),
        DeleteOutcome::ReadOnly => shell.complete_with_status(0),
        DeleteOutcome::Cancelled => shell.complete_with_status(1),
    }
}

struct Request {
    tree: bool,
    quiet: bool,
    prompt: bool,
    force: bool,
    attributes: Option<String>,
    paths: Vec<String>,
}

fn parse(arguments: ArgumentTail<'_>) -> io::Result<Request> {
    let mut tree = false;
    let mut quiet = false;
    let mut prompt = false;
    let mut force = false;
    let mut attributes = None;
    let mut paths = Vec::new();
    for part in compact::required(arguments)? {
        let arg = part.decode();
        if let Argument::Operand(_) = part {
            paths.push(arg);
            continue;
        }
        let upper = arg.to_ascii_uppercase();
        match upper.as_str() {
            "/S" => tree = true,
            "/A" => attributes = Some(String::new()),
            _ if upper.starts_with("/A:") => {
                let criteria = &upper[3..];
                if !criteria.chars().all(|ch| "DRHSALI-".contains(ch)) {
                    return Err(io::Error::other("Invalid DEL attributes"));
                }
                attributes = Some(criteria.to_owned());
            }
            "/Q" => quiet = true,
            "/P" => prompt = true,
            "/F" => force = true,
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
    Ok(Request {
        tree,
        quiet,
        prompt,
        force,
        attributes,
        paths,
    })
}

enum DeleteOutcome {
    Finished,
    ReadOnly,
    Cancelled,
}

struct Selection {
    directory: PathBuf,
    patterns: Vec<String>,
    masks: Vec<Wildcard>,
}

impl Selection {
    fn confirmation(&self, request: &Request) -> Option<(&str, &Wildcard)> {
        if request.prompt || request.quiet {
            return None;
        }
        self.patterns
            .iter()
            .map(String::as_str)
            .zip(&self.masks)
            .find(|(name, _)| matches!(*name, "*" | "*.*"))
    }
}

fn remove(shell: &Shell, streams: &mut Streams, request: &Request) -> io::Result<DeleteOutcome> {
    let allow_readonly = request.force
        || request.attributes.as_deref().is_some_and(|criteria| {
            criteria
                .match_indices('R')
                .any(|(index, _)| !criteria[..index].ends_with('-'))
        });
    let mut refused_readonly = false;
    let mut selections = Vec::<Selection>::new();
    for operand in &request.paths {
        let path = shell.paths.resolve_path(operand)?;
        let (directory, pattern) = if path.is_dir() {
            (path, "*")
        } else {
            let (parent, pattern) = parent_pattern(operand);
            (shell.paths.resolve_path(parent)?, pattern)
        };
        if !directory.is_dir() {
            streams.write_stderr_line("The system cannot find the file specified.")?;
            return Ok(DeleteOutcome::Cancelled);
        }
        if let Some(selection) = selections
            .iter_mut()
            .find(|item| item.directory == directory)
        {
            selection.patterns.push(pattern.to_owned());
            selection
                .masks
                .push(Wildcard::new(pattern, WildcardMode::Dos));
        } else {
            selections.push(Selection {
                directory,
                patterns: vec![pattern.to_owned()],
                masks: vec![Wildcard::new(pattern, WildcardMode::Dos)],
            });
        }
    }
    let attributes = request.attributes.as_deref();
    for selection in &selections {
        if let Some((pattern, mask)) = selection.confirmation(request)
            && confirmation_required(&selection.directory, None, mask, attributes)?
        {
            let shown = shell.paths.display_path(&selection.directory.join(pattern));
            if !confirm(streams, &format!("{shown}, Are you sure (Y/N)? "))? {
                return Ok(DeleteOutcome::Cancelled);
            }
        }
    }
    for selection in &selections {
        let confirm_all = selection.confirmation(request);
        let mut found = false;
        let cancelled = std::cell::Cell::new(false);
        let mut visit = |directory: &Path, listing: &Directory| -> io::Result<()> {
            if directory != selection.directory
                && let Some((pattern, mask)) = confirm_all
                && confirmation_required(directory, Some(listing), mask, attributes)?
            {
                let shown = shell.paths.display_path(&directory.join(pattern));
                if !confirm(streams, &format!("{shown}, Are you sure (Y/N)? "))? {
                    cancelled.set(true);
                    return Ok(());
                }
            }
            for mask in &selection.masks {
                for path in listing.matches(mask)? {
                    let metadata = match path.symlink_metadata() {
                        Ok(metadata) => metadata,
                        Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                        Err(error) => return Err(error),
                    };
                    let flags = dos_attributes(&path, &metadata);
                    if !attribute_match(flags, attributes) {
                        continue;
                    }
                    // A matching directory suppresses the missing-pattern diagnostic.
                    found = true;
                    if metadata.is_dir() {
                        continue;
                    }
                    let shown = shell.paths.display_path(&path);
                    if request.prompt && !confirm(streams, &format!("{shown}, Delete (Y/N)? "))? {
                        continue;
                    }
                    if flags & READONLY != 0 {
                        if !allow_readonly {
                            streams.write_stdout_line(&shown)?;
                            streams.write_stderr_line("Access is denied.")?;
                            refused_readonly = true;
                            continue;
                        }
                        #[cfg(windows)]
                        crate::platform::transfer::clear_readonly(&path)?;
                    }
                    fs::remove_file(&path)?;
                    if request.tree {
                        streams.write_stdout_line(&format!("Deleted file - {shown}"))?;
                    }
                }
            }
            Ok(())
        };
        if request.tree {
            walk_filtered(&selection.directory, |_| !cancelled.get(), &mut visit)?;
        } else {
            visit(&selection.directory, &Directory::new(&selection.directory))?;
        }
        if cancelled.get() {
            return Ok(DeleteOutcome::Cancelled);
        }
        if !found {
            let path = selection.directory.join(&selection.patterns[0]);
            streams.write_stderr_line(&format!(
                "Could Not Find {}",
                shell.paths.display_path(&path)
            ))?;
        }
    }
    Ok(if refused_readonly {
        DeleteOutcome::ReadOnly
    } else {
        DeleteOutcome::Finished
    })
}

fn confirmation_required(
    directory: &Path,
    listing: Option<&Directory>,
    mask: &Wildcard,
    attributes: Option<&str>,
) -> io::Result<bool> {
    // CMD considers the directory's dot entry as well as the selected files.
    let metadata = directory.metadata()?;
    if attribute_match(dos_attributes(directory, &metadata), attributes) {
        return Ok(true);
    }
    let owned;
    let listing = if let Some(listing) = listing {
        listing
    } else {
        owned = Directory::new(directory);
        &owned
    };
    for path in listing.matches(mask)? {
        let metadata = path.symlink_metadata()?;
        if !metadata.is_dir() && attribute_match(dos_attributes(&path, &metadata), attributes) {
            return Ok(true);
        }
    }
    Ok(false)
}
