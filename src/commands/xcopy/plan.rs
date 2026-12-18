//! Choose what XCOPY should copy. Wait until execution to ask the user
//! about overwrites or remove files that block directory creation.

use std::{
    io,
    path::{Path, PathBuf},
};

use super::{Options, destination::blocking_file};
use crate::filesystem::{self, WildcardMode, is_hidden};
use crate::platform::metadata::readonly;
use crate::shell::Shell;

pub(super) enum CopyStep {
    File { source: PathBuf, relative: PathBuf },
    CreateDirectory(PathBuf),
    CheckDirectoryBlocker { source: PathBuf, relative: PathBuf },
}

pub(super) enum Discovery {
    Empty,
    Rejected(String),
    Ready(Plan),
}

pub(super) struct Plan {
    pub(super) steps: Vec<CopyStep>,
    pub(super) writable_blockers: Vec<(PathBuf, PathBuf)>,
    pub(super) destination_root: PathBuf,
    pub(super) source_directory: bool,
    pub(super) has_wildcard_source: bool,
    pub(super) file_hint: bool,
    pub(super) recursive_rename: Option<std::ffi::OsString>,
    pub(super) report_missing: bool,
}

pub(super) fn discover(
    shell: &Shell,
    source: &str,
    destination: &str,
    options: &Options,
) -> io::Result<Discovery> {
    let source_path = shell.paths.resolve_path(source)?;
    let source_directory = source_path.is_dir();
    let has_wildcard_source = filesystem::has_wildcards(source);
    // For a single source file, `xcopy in.txt out.txt*` tells XCOPY
    // that out.txt is a file. Strip the star before resolving its path.
    let file_hint = (!source_directory && !has_wildcard_source)
        .then(|| destination.strip_suffix('*'))
        .flatten()
        .filter(|name| {
            !filesystem::has_wildcards(name) && !filesystem::parent_pattern(name).1.is_empty()
        });
    let mut destination_root = shell.paths.resolve_path(file_hint.unwrap_or(destination))?;
    // A name ending in * renames each match in its own directory.
    let recursive_rename = if options.recursive && file_hint.is_some() {
        let name = destination_root
            .file_name()
            .ok_or(io::ErrorKind::InvalidInput)?
            .to_owned();
        destination_root.pop();
        Some(name)
    } else {
        None
    };
    let mut steps = Vec::new();
    let mut writable_blockers = Vec::new();
    let mut existing_update_directory = false;
    let mut root_has_match = false;
    let mut excluded_files = false;
    let mut excluded_directories = false;
    // A literal name must exist at the top level before it can
    // select identically named files deeper in the tree.
    let recursive_name = options.recursive && !source_directory && !has_wildcard_source;
    if recursive_name
        && !source_path.is_file()
        && !(options.preserve_link && source_path.is_symlink())
    {
        let (_, name) = filesystem::parent_pattern(source);
        return Ok(Discovery::Rejected(format!("File not found - {name}")));
    }
    // Treat an existing single-file target as a rename. Never
    // overwrite it repeatedly with matches from different directories.
    let search_tree = recursive_name
        && (recursive_rename.is_some()
            || destination_root.is_dir()
            || destination.ends_with(['/', '\\']));
    let base = if source_directory {
        source_path.as_path()
    } else {
        source_path.parent().ok_or(io::ErrorKind::InvalidInput)?
    };
    if !base.is_dir() {
        return Ok(Discovery::Empty);
    }
    if (source_directory || options.recursive)
        && filesystem::resolved(&destination_root)?.starts_with(base.canonicalize()?)
    {
        return Ok(Discovery::Rejected("Cannot perform a cyclic copy".into()));
    }
    if source_directory || has_wildcard_source || search_tree {
        let pattern = if source_directory {
            "*"
        } else {
            filesystem::parent_pattern(source).1
        };
        let mask = filesystem::Wildcard::new(pattern, WildcardMode::Dos);
        // Windows includes `.` and `..` in the initial wildcard search.
        // Matching any directory prevents a “file not found” message,
        // even though the directory itself isn't a file to copy.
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
            let relative = directory.strip_prefix(base).unwrap_or(Path::new(""));
            if !relative.as_os_str().is_empty() {
                if options.update_only && options.empty_directories {
                    existing_update_directory |= destination_root.join(relative).is_dir();
                } else if inspect_blockers {
                    let target = destination_root.join(relative);
                    if let Some(info) = blocking_file(&target) {
                        if readonly(&target, &info) {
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
                    let relative = file.strip_prefix(base).unwrap().to_owned();
                    steps.push(CopyStep::File {
                        source: file,
                        relative,
                    });
                }
            }
            Ok(())
        };
        if options.recursive {
            filesystem::walk_filtered(base, include_directory, &mut collect)?;
        } else if include_directory(base) {
            collect(base, &filesystem::Directory::new(base))?;
        }
    } else if source_path.is_file()
        || (options.preserve_link
            && source_path
                .symlink_metadata()
                .is_ok_and(|info| info.is_symlink()))
    {
        if options.excludes_path(shell, &source_path, false) {
            return Ok(Discovery::Empty);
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
            return Ok(Discovery::Empty);
        }
        steps.retain(|step| !matches!(step, CopyStep::File { .. }));
    }
    let report_missing = !options.tree_only
        && if has_wildcard_source {
            !options.list_only && !root_has_match && !existing_update_directory
        } else {
            !(source_directory && options.list_only || excluded_files || excluded_directories)
        };
    Ok(Discovery::Ready(Plan {
        steps,
        writable_blockers,
        destination_root,
        source_directory,
        has_wildcard_source,
        file_hint: file_hint.is_some() && !options.recursive,
        recursive_rename,
        report_missing,
    }))
}
