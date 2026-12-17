//! XCOPY request preparation, traversal, and transfer policy.

mod destination;
mod plan;

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use chrono::{Local, NaiveDate};

use super::compact::{self, Argument};
use super::options::ParseError;
use crate::filesystem;
use crate::io::Streams;
use crate::io::file::same_file_contents;
use crate::io::terminal::{OverwritePolicy, confirm, key};
use crate::platform::metadata::{READONLY, clear_dos_flag, readonly};
use crate::platform::transfer::clear_readonly;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::{ArgumentTail, strip_outer_quotes, unescape_carets};
use destination::{
    DestinationDirectories, blocking_file, remove_unused_blockers, source_tree_contains_file,
};
use plan::{CopyStep, Plan};

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: ArgumentTail<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    let Request {
        options,
        source,
        destination,
    } = match parse(shell, argument_tail) {
        Ok(request) => request,
        Err(ParseError::Io(error)) => return Err(error),
        Err(ParseError::Usage(message)) => {
            streams.write_stderr_line(&message)?;
            return shell.complete_with_status(4);
        }
    };
    let mut options = options;
    if let Err(operand) = options.read_exclusions(shell) {
        streams.write_stderr_line(&format!("Can't read file: {operand}"))?;
        streams.write_stderr_line("")?;
        if !options.tree_only {
            streams.write_stdout_line(if options.list_only {
                "0 File(s)"
            } else {
                "0 File(s) copied"
            })?;
        }
        return shell.complete_with_status(4);
    }
    if let Some(message) = unsupported_request_reason(&options, &source, &destination) {
        streams.write_stderr_line(message)?;
        return shell.complete_with_status(4);
    }
    if options.wait {
        write!(
            streams.stdout_mut(),
            "Press any key when ready to begin copying file(s)"
        )?;
        streams.stdout_mut().flush()?;
        let Some(key) = key(streams, None)? else {
            return shell.complete_with_status(2);
        };
        streams.write_stdout_line(&key.to_string())?;
    }
    let result = copy_files(shell, &source, &destination, &options, streams);
    report(shell, streams, &options, result)
}

struct Request {
    options: Options,
    source: String,
    destination: String,
}

#[derive(Default)]
struct Options {
    recursive: bool,
    empty_directories: bool,
    assume_directory_destination: bool,
    overwrite: bool,
    list_only: bool,
    quiet: bool,
    copy_newer_only: bool,
    minimum_date: Option<NaiveDate>,
    update_only: bool,
    tree_only: bool,
    full_names: bool,
    include_hidden: bool,
    preserve_readonly: bool,
    overwrite_readonly: bool,
    verify: bool,
    ignore_errors: bool,
    wait: bool,
    prompt: bool,
    preserve_link: bool,
    use_short_names: bool,
    restartable: bool,
    compress: bool,
    allow_decrypted: bool,
    unbuffered: bool,
    archive_only: bool,
    clear_archive: bool,
    owner: bool,
    audit: bool,
    assume_file_destination: bool,
    sparse: bool,
    force_dense_copy: bool,
    no_clone: bool,
    exclusion_files: Vec<String>,
    excludes: Vec<String>,
}

impl Options {
    fn read_exclusions(&mut self, shell: &Shell) -> Result<(), String> {
        for operand in &self.exclusion_files {
            if operand.contains('"') {
                return Err(operand.clone());
            }
            let data = shell
                .paths
                .resolve_path(operand)
                .and_then(fs::read_to_string)
                .map_err(|_| operand.clone())?;
            self.excludes.extend(
                data.lines()
                    .filter(|line| !line.is_empty())
                    .map(|line| line.to_ascii_lowercase().replace('/', "\\")),
            );
        }
        Ok(())
    }

    fn excludes_path(&self, shell: &Shell, path: &Path, directory: bool) -> bool {
        if self.excludes.is_empty() {
            return false;
        }
        let mut name = shell
            .paths
            .display_path(path)
            .to_ascii_lowercase()
            .replace('/', "\\");
        if directory && !name.ends_with('\\') {
            name.push('\\');
        }
        // XCOPY exclusion-file entries are path substrings. A trailing separator
        // allows an entry to identify a directory distinctly from a filename.
        self.excludes.iter().any(|item| name.contains(item))
    }
}

// The list after /EXCLUDE: may contain quoted paths and slashes.
// Help detection must respect the same boundary as option parsing.
pub(super) fn takes_rest(part: &str) -> bool {
    part.get(..9)
        .is_some_and(|s| s.eq_ignore_ascii_case("/EXCLUDE:"))
}

fn parse(shell: &Shell, argument_tail: ArgumentTail<'_>) -> Result<Request, ParseError> {
    let mut options = Options {
        overwrite: shell.in_batch(),
        ..Options::default()
    };
    let mut names = Vec::new();
    for part in compact::scan_with(argument_tail, takes_rest) {
        let arg = part.decode();
        let Argument::Switch(raw) = part else {
            names.push(arg);
            continue;
        };
        let upper = arg.to_ascii_uppercase();
        match upper.as_str() {
            "/S" => options.recursive = true,
            "/E" => {
                options.empty_directories = true;
                options.recursive = true;
            }
            "/I" => options.assume_directory_destination = true,
            "/-I" => options.assume_file_destination = true,
            "/Y" => options.overwrite = true,
            "/-Y" => options.overwrite = false,
            "/L" => options.list_only = true,
            "/Q" => options.quiet = true,
            "/D" => options.copy_newer_only = true,
            "/U" => options.update_only = true,
            "/T" => {
                options.tree_only = true;
                options.recursive = true;
            }
            "/F" => options.full_names = true,
            "/H" => options.include_hidden = true,
            "/K" => options.preserve_readonly = true,
            "/R" => options.overwrite_readonly = true,
            "/V" => options.verify = true,
            "/C" => options.ignore_errors = true,
            "/W" => options.wait = true,
            "/P" => options.prompt = true,
            "/B" => options.preserve_link = true,
            "/N" => options.use_short_names = true,
            "/Z" => options.restartable = true,
            "/COMPRESS" => options.compress = true,
            "/G" => options.allow_decrypted = true,
            "/J" => options.unbuffered = true,
            "/SPARSE" => options.sparse = true,
            "/-SPARSE" => options.force_dense_copy = true,
            "/NOCLONE" => options.no_clone = true,
            "/A" | "/M" => {
                options.archive_only = true;
                options.clear_archive = upper == "/M";
            }
            "/O" => options.owner = true,
            "/X" => {
                options.owner = true;
                options.audit = true;
            }
            _ if upper.starts_with("/EXCLUDE:") => {
                let raw = unescape_carets(strip_outer_quotes(raw));
                let payload = raw.split_once(':').map_or("", |(_, payload)| payload);
                options.exclusion_files.extend(
                    payload
                        .split('+')
                        .filter(|operand| !operand.is_empty())
                        .map(str::to_owned),
                );
            }
            _ if upper.starts_with("/D:") => {
                let Ok(date) = NaiveDate::parse_from_str(&arg[3..], "%m-%d-%Y") else {
                    return Err(ParseError::Usage("Invalid date".into()));
                };
                options.minimum_date = Some(date);
            }
            _ => {
                return Err(ParseError::Usage(format!("Invalid switch - {arg}")));
            }
        }
    }
    let mut names = names.into_iter();
    let (source, destination) = match (names.next(), names.next(), names.next()) {
        (Some(source), destination, None) => (source, destination.unwrap_or_else(|| ".".into())),
        _ => {
            return Err(ParseError::Usage(
                "XCOPY requires a source and at most one destination".into(),
            ));
        }
    };
    Ok(Request {
        options,
        source,
        destination,
    })
}

fn unsupported_request_reason(
    options: &Options,
    source: &str,
    destination: &str,
) -> Option<&'static str> {
    if !cfg!(windows)
        && (options.restartable || options.compress)
        && [source, destination]
            .iter()
            .any(|path| path.starts_with("\\\\"))
    {
        return Some("XCOPY restartable or compressed network transfers are unavailable");
    }
    if !cfg!(windows) && options.owner {
        return Some("XCOPY Windows security metadata is unavailable on this host");
    }
    None
}

fn copy_files(
    shell: &Shell,
    source: &str,
    destination: &str,
    options: &Options,
    streams: &mut Streams,
) -> io::Result<CopySummary> {
    let Some(Plan {
        steps,
        writable_blockers,
        mut destination_root,
        source_directory,
        has_wildcard_source,
        file_hint,
        report_missing,
    }) = plan::discover(shell, source, destination, options)?
    else {
        return Ok(CopySummary::default());
    };
    let (_, pattern) = filesystem::parent_pattern(source);
    if steps.is_empty() {
        remove_unused_blockers(&writable_blockers, options.ignore_errors)?;
        if report_missing {
            streams.write_stderr_line(&format!("File not found - {pattern}"))?;
        }
        return Ok(CopySummary::default());
    }
    let directory = if file_hint {
        false
    } else if destination_root.is_dir() || destination.ends_with(['\\', '/']) {
        true
    } else if destination_root.exists()
        || options.assume_file_destination && !source_directory && !has_wildcard_source
    {
        false
    } else if options.assume_directory_destination && (source_directory || has_wildcard_source) {
        true
    } else {
        use std::io::Write;
        streams.write_stdout_line(&format!("Does {destination} specify a file name"))?;
        streams.write_stdout_line("or directory name on the target")?;
        streams
            .stdout_mut()
            .write_all(b"(F = file, D = directory)? ")?;
        streams.stdout_mut().flush()?;
        let answer = key(streams, None)?;
        if let Some(ch) = answer {
            streams.write_stdout_line(&ch.to_string())?;
        }
        match answer {
            Some('d' | 'D') => true,
            Some('f' | 'F') => false,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "XCOPY requires a destination type",
                ));
            }
        }
    };
    if !directory && !matches!(steps.as_slice(), [CopyStep::File { .. }]) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "XCOPY requires a directory destination",
        ));
    }
    if !destination_root.is_absolute() {
        destination_root = shell.paths.host_working_dir().join(destination_root);
    }
    let mut directories = DestinationDirectories {
        root: &destination_root,
        blocked: Vec::new(),
    };
    let mut selected = false;
    let mut summary = CopySummary::default();
    let mut overwrite = OverwritePolicy::new(options.overwrite);
    for step in steps {
        let (file, relative) = match step {
            CopyStep::File { source, relative } => (source, relative),
            CopyStep::CreateDirectory(relative) => {
                selected = true;
                if !options.list_only
                    && !directories.prepare(
                        shell,
                        &destination_root.join(relative),
                        options.ignore_errors,
                        streams,
                    )?
                    && !options.ignore_errors
                {
                    summary.status = 4;
                    return Ok(summary);
                }
                continue;
            }
            CopyStep::CheckDirectoryBlocker { source, relative } => {
                let target = destination_root.join(relative);
                // Stock checks the directory when its source subtree has files,
                // before applying the wildcard, date, and exclusion filters.
                if blocking_file(&target)
                    .as_ref()
                    .is_some_and(|info| readonly(&target, info))
                    && source_tree_contains_file(&source)?
                {
                    directories.report_blocked(shell, &target, streams)?;
                    if !options.ignore_errors {
                        summary.status = 4;
                        return Ok(summary);
                    }
                }
                continue;
            }
        };
        if options.archive_only && !crate::platform::metadata::archived(&file)? {
            continue;
        }
        let destination = if directory {
            let mut path = destination_root.join(&relative);
            #[cfg(windows)]
            if options.use_short_names
                && let Some(short) = crate::platform::metadata::short_name(&file)
            {
                path.set_file_name(short);
            }
            #[cfg(not(windows))]
            let _ = (&mut path, options.use_short_names);
            path
        } else {
            destination_root.clone()
        };
        if directories.is_blocked(&destination) {
            continue;
        }
        if options.update_only && !destination.is_file() {
            continue;
        }
        if let Some(minimum) = options.minimum_date {
            let dated_path = if options.update_only {
                &destination
            } else {
                &file
            };
            let modified: chrono::DateTime<Local> = dated_path.metadata()?.modified()?.into();
            if modified.date_naive() < minimum {
                continue;
            }
        }
        selected = true;
        if options.tree_only {
            if !options.copy_newer_only
                || !destination.is_file()
                || file.metadata()?.modified()? > destination.metadata()?.modified()?
            {
                summary.count += 1;
            }
            continue;
        }
        let source_display_path = if options.update_only {
            shell.paths.display_path(&file)
        } else if !source_directory && !has_wildcard_source && !source.contains(['/', '\\', ':']) {
            let actual = shell.paths.display_path(&file);
            crate::filesystem::ShellPaths::drive_prefix(&actual).map_or_else(
                || source.to_owned(),
                |(drive, _)| format!("{drive}:{source}"),
            )
        } else if !source.starts_with(['/', '\\'])
            && crate::filesystem::ShellPaths::drive_prefix(source).is_none()
        {
            let prefix = if source_directory {
                source
            } else {
                filesystem::parent_pattern(source).0
            };
            let mut path = prefix.replace('/', "\\");
            if !path.is_empty() && !path.ends_with('\\') {
                path.push('\\');
            }
            path.push_str(&relative.to_string_lossy().replace('/', "\\"));
            path
        } else {
            shell.paths.display_path(&file)
        };
        if options.prompt && !confirm(streams, &format!("{source_display_path} (Y/N)? "))? {
            continue;
        }
        if destination.exists() {
            if crate::platform::metadata::same_file(&file, &destination)? {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Cannot copy a file onto itself",
                ));
            }
            if options.copy_newer_only
                && file.metadata()?.modified()? <= destination.metadata()?.modified()?
            {
                continue;
            }
            if !options.list_only
                && !overwrite.allows(streams, || {
                    format!(
                        "Overwrite {} (Yes/No/All)? ",
                        shell.paths.display_path(&destination)
                    )
                })?
            {
                continue;
            }
        }
        if !options.list_only
            && let Some(parent) = destination.parent()
            && !directories.prepare(shell, parent, options.ignore_errors, streams)?
        {
            if !options.ignore_errors {
                summary.status = 4;
                return Ok(summary);
            }
            continue;
        }
        if !options.quiet {
            let text = if options.full_names {
                format!(
                    "{} -> {}",
                    shell.paths.display_path(&file),
                    shell.paths.display_path(&destination)
                )
            } else {
                source_display_path
            };
            streams.write_stdout_line(&text)?;
        }
        if !options.list_only {
            let copy = copy_entry(&file, &destination, options);
            if let Err(error) = copy {
                if !options.ignore_errors {
                    return Err(error);
                }
                streams.write_stderr_line(&error.to_string())?;
                continue;
            }
        }
        summary.count += 1;
    }
    remove_unused_blockers(&writable_blockers, options.ignore_errors)?;
    // Stock XCOPY reports a missing wildcard when it finds nothing in the
    // source root and all recursive candidates fail the selection filters.
    if has_wildcard_source && report_missing && !selected {
        streams.write_stderr_line(&format!("File not found - {pattern}"))?;
    }
    Ok(summary)
}

fn copy_entry(file: &Path, destination: &Path, options: &Options) -> io::Result<()> {
    if options.preserve_link && file.symlink_metadata()?.is_symlink() {
        return crate::platform::transfer::copy_link(file, destination);
    }
    if destination.is_file() && readonly(destination, &destination.metadata()?) {
        if !options.overwrite_readonly {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Access denied",
            ));
        }
        clear_readonly(destination)?;
    }
    crate::platform::transfer::copy_with_options(
        file,
        destination,
        crate::platform::transfer::CopyOptions {
            #[cfg(windows)]
            allow_decrypted: options.allow_decrypted,
            #[cfg(windows)]
            unbuffered: options.unbuffered,
            sparse: options.sparse,
            dense: options.force_dense_copy,
            no_clone: options.no_clone,
            #[cfg(windows)]
            compress: options.compress,
            #[cfg(windows)]
            restartable: options.restartable,
        },
    )?;
    #[cfg(unix)]
    crate::platform::metadata::copied_file(file, destination)?;
    if !options.preserve_readonly {
        clear_dos_flag(destination, &destination.metadata()?, READONLY)?;
    }
    if options.verify && !same_file_contents(file, destination)? {
        return Err(io::Error::other("File verification failed"));
    }
    #[cfg(windows)]
    {
        if options.owner {
            crate::platform::transfer::copy_security(file, destination, options.audit)?;
        }
    }
    if options.clear_archive {
        crate::platform::metadata::clear_archive(file)?;
    }
    Ok(())
}

#[derive(Default)]
struct CopySummary {
    count: usize,
    status: i32,
}

fn report(
    shell: &mut Shell,
    streams: &mut Streams,
    options: &Options,
    result: io::Result<CopySummary>,
) -> ExecutionResult {
    match result {
        Ok(CopySummary { count, status }) => {
            if options.list_only || !options.tree_only {
                let units = if options.list_only {
                    "File(s)"
                } else {
                    "File(s) copied"
                };
                streams.write_stdout_line(&format!("{count} {units}"))?;
            }
            shell.complete_with_status(status)
        }
        Err(error) => {
            streams.write_stderr_line(&error.to_string())?;
            shell.complete_with_status(
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied
                ) {
                    4
                } else {
                    5
                },
            )
        }
    }
}
