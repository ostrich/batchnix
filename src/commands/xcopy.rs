//! XCOPY request preparation, traversal, and transfer policy.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::{Local, NaiveDate};

use super::options::{ParseError, is_switch};
use crate::filesystem::is_hidden;
use crate::filesystem::{self, WildcardMode};
use crate::io::Streams;
use crate::io::file::same_file_contents;
use crate::io::terminal::{OverwritePolicy, confirm, key};
use crate::platform::transfer::clear_readonly;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::{decode_operand, raw_argument_words, strip_outer_quotes, unescape_carets};

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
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

fn parse(shell: &Shell, argument_tail: &str) -> Result<Request, ParseError> {
    let mut options = Options {
        overwrite: shell.in_batch(),
        ..Options::default()
    };
    let mut names = Vec::new();
    for raw in raw_argument_words(argument_tail) {
        let arg = decode_operand(raw);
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
            _ if is_switch(&arg) => {
                return Err(ParseError::Usage(format!("Invalid switch - {arg}")));
            }
            _ => names.push(arg),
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
    if !cfg!(windows) && (options.archive_only || options.owner) {
        return Some("XCOPY Windows archive or security metadata is unavailable on this host");
    }
    None
}

enum CopyStep {
    File { source: PathBuf, relative: PathBuf },
    CreateDirectory(PathBuf),
    CheckDirectoryBlocker { source: PathBuf, relative: PathBuf },
}

fn copy_files(
    shell: &Shell,
    source: &str,
    destination: &str,
    options: &Options,
    streams: &mut Streams,
) -> io::Result<CopySummary> {
    let source_path = shell.paths.resolve_path(source)?;
    let source_directory = source_path.is_dir();
    let has_wildcard_source = filesystem::has_wildcards(source);
    // XCOPY treats a single trailing star after a literal destination filename
    // as a file-type hint when copying a single named file.
    let file_hint = (!source_directory && !has_wildcard_source)
        .then(|| destination.strip_suffix('*'))
        .flatten()
        .filter(|name| {
            !filesystem::has_wildcards(name) && !filesystem::parent_pattern(name).1.is_empty()
        });
    let mut destination_root = shell.paths.resolve_path(file_hint.unwrap_or(destination))?;
    let mut steps = Vec::new();
    let mut writable_blockers = Vec::new();
    let mut existing_update_directory = false;
    let mut root_has_match = false;
    let mut excluded_files = false;
    let mut excluded_directories = false;
    if source_directory || has_wildcard_source {
        let (base, pattern) = if source_directory {
            (source_path, "*")
        } else {
            let (prefix, pattern) = filesystem::parent_pattern(source);
            (shell.paths.resolve_path(prefix)?, pattern)
        };
        let mask = filesystem::Wildcard::new(pattern, WildcardMode::Dos);
        // Windows includes the dot directory entries in the initial wildcard
        // lookup. A matching directory suppresses the missing-file diagnostic
        // without becoming a file transfer.
        root_has_match = mask.matches(".") || mask.matches("..");
        let inspect_blockers = !options.update_only
            && !options.list_only
            && !options.tree_only
            && !options.empty_directories;
        let mut include_directory = |path: &Path| {
            let excluded = options.excludes_path(shell, path, true);
            excluded_directories |= excluded;
            !excluded
        };
        let mut collect = |directory: &Path, listing: &filesystem::Directory| -> io::Result<()> {
            let relative = directory.strip_prefix(&base).unwrap_or(Path::new(""));
            if !relative.as_os_str().is_empty() {
                if options.update_only && options.empty_directories {
                    existing_update_directory |= destination_root.join(relative).is_dir();
                } else if inspect_blockers {
                    let target = destination_root.join(relative);
                    if let Some(permissions) = blocking_file(&target) {
                        if permissions.readonly() {
                            steps.push(CopyStep::CheckDirectoryBlocker {
                                source: directory.to_owned(),
                                relative: relative.to_owned(),
                            });
                        } else {
                            writable_blockers.push((directory.to_owned(), target));
                        }
                    }
                }
            }
            let mut listed_directory = options.empty_directories && !options.update_only;
            if listed_directory {
                steps.push(CopyStep::CreateDirectory(relative.to_owned()));
            }
            let mut matches = listing.matches(&mask)?;
            matches.sort_by_cached_key(|path| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase()
            });
            for file in matches {
                let info = file.symlink_metadata()?;
                let copyable = info.is_file()
                    || (info.is_symlink() && (options.preserve_link || file.is_file()));
                let visible = options.include_hidden || !is_hidden(&file, &info);
                root_has_match |=
                    relative.as_os_str().is_empty() && visible && (copyable || info.is_dir());
                if copyable && visible {
                    if options.excludes_path(shell, &file, false) {
                        excluded_files = true;
                        continue;
                    }
                    if options.tree_only && !listed_directory {
                        steps.push(CopyStep::CreateDirectory(relative.to_owned()));
                        listed_directory = true;
                    }
                    let relative = file.strip_prefix(&base).unwrap().to_owned();
                    steps.push(CopyStep::File {
                        source: file,
                        relative,
                    });
                }
            }
            Ok(())
        };
        if !base.is_dir() {
            return Ok(CopySummary::default());
        }
        if options.recursive {
            filesystem::walk_filtered(&base, include_directory, &mut collect)?;
        } else if include_directory(&base) {
            collect(&base, &filesystem::Directory::new(&base))?;
        }

        if source_directory
            && (destination_root.starts_with(&base)
                || destination_root
                    .canonicalize()
                    .is_ok_and(|path| base.canonicalize().is_ok_and(|base| path.starts_with(base))))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Cannot copy a directory into itself",
            ));
        }
    } else if source_path.is_file()
        || (options.preserve_link
            && source_path
                .symlink_metadata()
                .is_ok_and(|info| info.is_symlink()))
    {
        if options.excludes_path(shell, &source_path, false) {
            return Ok(CopySummary::default());
        }
        let source_path = filesystem::long_filename(source_path);
        let name = source_path.file_name().unwrap_or_default().to_owned();
        steps.push(CopyStep::File {
            source: source_path,
            relative: PathBuf::from(name),
        });
    }

    if options.tree_only && !options.list_only {
        if options.update_only {
            return Ok(CopySummary::default());
        }
        steps.retain(|step| !matches!(step, CopyStep::File { .. }));
    }
    let report_missing = !options.tree_only
        && if has_wildcard_source {
            !options.list_only && !root_has_match && !existing_update_directory
        } else {
            !(source_directory && options.list_only || excluded_files || excluded_directories)
        };
    let (_, pattern) = filesystem::parent_pattern(source);
    if steps.is_empty() {
        remove_unused_blockers(&writable_blockers, options.ignore_errors)?;
        if report_missing {
            streams.write_stderr_line(&format!("File not found - {pattern}"))?;
        }
        return Ok(CopySummary::default());
    }
    let directory = if file_hint.is_some() {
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
                if blocking_file(&target).is_some_and(|permissions| permissions.readonly())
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
        #[cfg(windows)]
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

fn blocking_file(path: &Path) -> Option<fs::Permissions> {
    path.symlink_metadata()
        .ok()
        .filter(fs::Metadata::is_file)
        .map(|info| info.permissions())
}

fn is_writable_blocker(path: &Path) -> bool {
    blocking_file(path).is_some_and(|permissions| !permissions.readonly())
}

fn remove_unused_blockers(blockers: &[(PathBuf, PathBuf)], ignore_errors: bool) -> io::Result<()> {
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

fn source_tree_contains_file(root: &Path) -> io::Result<bool> {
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

struct DestinationDirectories<'a> {
    root: &'a Path,
    blocked: Vec<PathBuf>,
}

impl DestinationDirectories<'_> {
    fn prepare(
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

    fn is_blocked(&self, path: &Path) -> bool {
        self.blocked.iter().any(|blocked| path.starts_with(blocked))
    }

    fn report_blocked(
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

fn copy_entry(file: &Path, destination: &Path, options: &Options) -> io::Result<()> {
    if options.preserve_link && file.symlink_metadata()?.is_symlink() {
        return crate::platform::transfer::copy_link(file, destination);
    }
    if destination.is_file() && destination.metadata()?.permissions().readonly() {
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
    if !options.preserve_readonly && destination.metadata()?.permissions().readonly() {
        clear_readonly(destination)?;
    }
    if options.verify && !same_file_contents(file, destination)? {
        return Err(io::Error::other("File verification failed"));
    }
    #[cfg(windows)]
    {
        if options.owner {
            crate::platform::transfer::copy_security(file, destination, options.audit)?;
        }
        if options.clear_archive {
            crate::platform::metadata::clear_archive(file)?;
        }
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
