//! Compare the two directory trees and plan the work without changing any files.

use std::collections::BTreeMap;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};

use super::names::{Aliases, check_length};
use super::options::{Move, Recursion, Request};
use super::selection::file;
use crate::filesystem::{matches_path, resolved};
use crate::platform::interrupt::Cancellation;
use crate::platform::metadata::{is_link, same_file};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Class {
    New,
    Newer,
    Older,
    Changed,
    Tweaked,
    Same,
    Mismatch,
    Extra,
}

impl Class {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::New => "New File",
            Self::Newer => "Newer",
            Self::Older => "Older",
            Self::Changed => "Changed",
            Self::Tweaked => "Tweaked",
            Self::Same => "Same",
            Self::Mismatch => "*MISMATCH",
            Self::Extra => "*EXTRA File",
        }
    }

    fn copy(self, request: &Request) -> bool {
        match self {
            Self::New => !request.flag("/XL"),
            Self::Newer => !request.flag("/XN"),
            Self::Older => !request.flag("/XO"),
            Self::Changed => !request.flag("/XC"),
            Self::Tweaked => request.flag("/IT"),
            Self::Same => request.flag("/IS"),
            Self::Mismatch | Self::Extra => false,
        }
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    pub(super) path: PathBuf,
    pub(super) metadata: Metadata,
}

impl Entry {
    fn read(path: PathBuf) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(&path)?;
        Ok(Self { path, metadata })
    }

    pub(super) fn is_link(&self) -> bool {
        is_link(&self.metadata)
    }

    fn links_to_directory(&self) -> bool {
        #[cfg(windows)]
        return crate::platform::metadata::is_directory_entry(&self.metadata);
        #[cfg(unix)]
        {
            self.path.metadata().is_ok_and(|metadata| metadata.is_dir())
        }
    }

    pub(super) fn len(&self) -> u64 {
        self.metadata.len()
    }
}

pub(super) struct File {
    pub(super) source: Entry,
    pub(super) destination: PathBuf,
    pub(super) previous: Option<Entry>,
    pub(super) class: Class,
    pub(super) selected: bool,
    pub(super) action: Option<FileAction>,
    pub(super) depth_blocked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FileAction {
    Data,
    EmptyFile,
    Link,
    Metadata,
}

impl File {
    pub(super) fn select_action(&mut self, request: &Request) {
        self.action = if !self.selected || !self.class.copy(request) {
            None
        } else if request.flag("/CREATE") {
            Some(FileAction::EmptyFile)
        } else if request.file_metadata.data && self.class != Class::Tweaked {
            Some(if self.source.is_link() {
                FileAction::Link
            } else {
                FileAction::Data
            })
        } else if self.previous.is_some() || self.depth_blocked {
            // If the destination file already exists, Windows ROBOCOPY can
            // delete the source with `/MOV /NOCOPY` or `/MOV /COPY:X` even
            // though it copied no file data. Keep the move step in the plan.
            // See review.move-empty and review.move-streams-only.
            Some(FileAction::Metadata)
        } else {
            None
        };
    }
}

pub(super) struct BranchFailure {
    pub(super) path: PathBuf,
    pub(super) error: io::Error,
}

pub(super) struct Conflict {
    pub(super) source: Entry,
    pub(super) destination: Entry,
}

pub(super) struct Directory {
    pub(super) source: Entry,
    pub(super) destination: PathBuf,
    pub(super) exists: bool,
    pub(super) create: bool,
    pub(super) blocked: bool,
    pub(super) conflicts: Vec<Conflict>,
    pub(super) files: Vec<File>,
    pub(super) excluded_extra_dirs: Vec<Entry>,
    pub(super) excluded_extra_files: Vec<Entry>,
    pub(super) extras: Vec<Entry>,
    pub(super) children: Vec<Directory>,
    pub(super) branch_failures: Vec<BranchFailure>,
}

impl Directory {
    pub(super) fn discover(
        source: &Path,
        destination: &Path,
        request: &Request,
        interrupt: Cancellation<'_>,
    ) -> io::Result<Self> {
        if request.flag("/256") {
            check_length(source, true)?;
            check_length(destination, true)?;
        }
        let source = Entry::read(source.to_owned())?;
        if !source.metadata.is_dir() || source.is_link() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "Invalid source directory",
            ));
        }
        let destination_entry = optional_entry(destination)?;
        if destination_entry
            .as_ref()
            .is_some_and(|entry| !entry.metadata.is_dir() || entry.is_link())
        {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "Invalid destination directory",
            ));
        }
        let from = resolved(&source.path)?;
        let to = resolved(destination)?;
        // An unpacked directory can be merged into its parent. The source
        // itself is then an extra directory, so a purge would delete it.
        let into_parent = from.parent() == Some(to.as_path());
        if to.starts_with(&from)
            || from.starts_with(&to) && (!into_parent || request.purge)
            || destination_entry.is_some() && same_file(&source.path, destination)?
        {
            return Err(io::Error::other("Source and destination overlap"));
        }
        check_path(destination)?;
        let tree = pair(
            source,
            destination.to_owned(),
            destination_entry.is_some(),
            Path::new(""),
            1,
            request,
            interrupt,
        )
        .map_err(|failure| failure.error)?;
        if into_parent {
            tree.check_parent_targets()?;
        }
        Ok(tree)
    }

    fn check_parent_targets(&self) -> io::Result<()> {
        // Moving stage/stage into stage's parent would write into the
        // source tree while workers are still reading it. Check the final
        // names after case matching and /FAT conversion, before any writes.
        let directories = self.children.iter().map(|child| &child.destination);
        let files = self.files.iter().map(|file| &file.destination);
        for target in directories.chain(files) {
            if let Some(entry) = optional_entry(target)?
                && (entry.is_link()
                    || entry.metadata.is_dir() && same_file(&self.source.path, target)?)
            {
                return Err(io::Error::other(format!(
                    "Unsafe destination inside parent directory: {}",
                    target.display()
                )));
            }
        }
        Ok(())
    }
}

fn pair(
    source: Entry,
    destination: PathBuf,
    exists: bool,
    relative: &Path,
    level: usize,
    request: &Request,
    interrupt: Cancellation<'_>,
) -> Result<Directory, BranchFailure> {
    // Read both directories before deciding which files exist only at
    // the destination. Treating a failed source read as an empty listing
    // could make /PURGE delete the entire destination directory.
    let sources = entries(&source.path, interrupt).map_err(|error| BranchFailure {
        path: source.path.clone(),
        error,
    })?;
    let mut targets = if exists {
        entries(&destination, interrupt).map_err(|error| BranchFailure {
            path: destination.clone(),
            error,
        })?
    } else {
        BTreeMap::new()
    };
    let mut directory = Directory {
        source,
        destination,
        exists,
        create: false,
        blocked: false,
        conflicts: Vec::new(),
        files: Vec::new(),
        excluded_extra_dirs: Vec::new(),
        excluded_extra_files: Vec::new(),
        extras: Vec::new(),
        children: Vec::new(),
        branch_failures: Vec::new(),
    };
    let descend = request.recursion != Recursion::Root && level < request.levels;
    let mut aliases = request
        .flag("/FAT")
        .then(|| Aliases::reserve(sources.keys()));
    for (key, source) in sources {
        if interrupt.requested() {
            return Err(BranchFailure {
                path: source.path,
                error: io::ErrorKind::Interrupted.into(),
            });
        }
        // Masks apply to the source spelling even when the destination uses
        // a DOS alias. Pair by that alias so a second run finds the same file.
        let name = source.path.file_name().unwrap();
        let child = relative.join(name);
        let alias = aliases.as_mut().map(|names| names.convert(&source.path));
        let target_key = alias.as_ref().map(|value| value.to_lowercase());
        let previous = targets.remove(target_key.as_ref().unwrap_or(&key));
        let target = previous.as_ref().map_or_else(
            || {
                directory
                    .destination
                    .join(alias.as_deref().map(std::ffi::OsStr::new).unwrap_or(name))
            },
            |entry| entry.path.clone(),
        );
        let source_is_dir = source.metadata.is_dir();
        if request.flag("/256") {
            for path in [&source.path, &target] {
                check_length(path, source_is_dir).map_err(|error| BranchFailure {
                    path: path.clone(),
                    error,
                })?;
            }
        }
        let source_is_link = source.is_link();
        let directory_link = source_is_link && source.links_to_directory();
        if source_is_link
            && (request.flag("/XJ") || request.flag(if directory_link { "/XJD" } else { "/XJF" }))
        {
            continue;
        }
        if level == 1 && request.purge && key == "system volume information" {
            continue;
        }
        if source_is_dir {
            if matches_path(&request.exclude_dirs, &source.path, &child) {
                continue;
            }
            let mut previous = previous;
            let mut blocked = false;
            if let Some(entry) = previous.as_ref()
                && (!entry.metadata.is_dir() || entry.is_link())
            {
                let selected = matches_path(&request.masks, &entry.path, &child)
                    && !matches_path(&request.exclude_files, &entry.path, &child);
                if level >= request.levels && entry.metadata.is_file() && !entry.is_link() {
                    if selected {
                        directory.extras.push(previous.take().unwrap());
                    }
                    continue;
                }
                if selected
                    && request.purge
                    && entry.metadata.is_file()
                    && !entry.is_link()
                    && !source_is_link
                    && level < request.levels
                {
                    directory.conflicts.push(Conflict {
                        source: source.clone(),
                        destination: previous.take().unwrap(),
                    });
                } else if !selected && descend && !request.flag("/XL") && !entry.is_link() {
                    // The destination has a file where the source has a directory.
                    // Even if the file doesn't match the mask, Windows ROBOCOPY
                    // still tries to enter the source directory.
                    previous = None;
                    blocked = true;
                } else {
                    directory
                        .files
                        .push(file(source, target, previous, &child, request).map_err(
                            |error| BranchFailure {
                                path: directory.source.path.clone(),
                                error,
                            },
                        )?);
                    continue;
                }
            }
            if descend && (previous.is_some() || !request.flag("/XL")) && !source_is_link {
                match pair(
                    source,
                    target,
                    previous.is_some(),
                    &child,
                    level + 1,
                    request,
                    interrupt,
                ) {
                    Ok(mut subtree) => {
                        subtree.blocked = blocked;
                        if subtree.create || subtree.exists || request.moving == Move::Tree {
                            directory.children.push(subtree);
                        }
                    }
                    Err(failure) if request.flag("/256") => return Err(failure),
                    Err(failure) => directory.branch_failures.push(failure),
                }
            } else if descend && source_is_link {
                directory.branch_failures.push(BranchFailure {
                    path: source.path,
                    error: io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Directory link requires exclusion",
                    ),
                });
            }
        } else {
            let mut planned =
                file(source, target, previous, &child, request).map_err(|error| BranchFailure {
                    path: directory.source.path.clone(),
                    error,
                })?;
            if let Some(entry) = planned.previous.as_ref()
                && entry.metadata.is_dir()
                && !entry.is_link()
            {
                let excluded = matches_path(&request.exclude_dirs, &entry.path, &child);
                if level >= request.levels && !planned.source.is_link() {
                    planned.previous = None;
                    planned.class = Class::New;
                    planned.depth_blocked = true;
                } else if !excluded
                    && !planned.selected
                    && level < request.levels
                    && (request.recursion != Recursion::Root
                        || request.flag("/X")
                        || matches_path(&request.masks, &entry.path, &child))
                {
                    directory.extras.push(planned.previous.take().unwrap());
                } else if !excluded
                    && planned.selected
                    && request.purge
                    && level < request.levels
                    && !planned.source.is_link()
                {
                    directory.conflicts.push(Conflict {
                        source: planned.source.clone(),
                        destination: planned.previous.take().unwrap(),
                    });
                    planned.class = Class::New;
                }
            }
            planned.select_action(request);
            directory.files.push(planned);
        }
    }
    directory
        .conflicts
        .sort_by_key(|conflict| conflict.source.metadata.is_dir());
    // An interrupted /Z copy is a sibling of its destination. Protect
    // only the exact checkpoint names needed by this run from /MIR.
    if request.flag("/Z") {
        for file in &directory.files {
            if file.action == Some(FileAction::Data) {
                targets.remove(&crate::platform::transfer::checkpoint_name(
                    &file.destination,
                ));
            }
        }
    }
    for (key, entry) in targets {
        if interrupt.requested() {
            return Err(BranchFailure {
                path: entry.path,
                error: io::ErrorKind::Interrupted.into(),
            });
        }
        if level == 1 && request.purge && key == "system volume information" {
            continue;
        }
        if request.flag("/256") {
            check_length(&entry.path, entry.metadata.is_dir()).map_err(|error| BranchFailure {
                path: entry.path.clone(),
                error,
            })?;
        }
        let child = relative.join(entry.path.file_name().unwrap());
        if entry.metadata.is_dir() {
            // Respect the depth limit. Without recursion, the file mask
            // also filters directory names found only at the destination
            // unless /X asks to show all extras.
            if level >= request.levels
                || (request.recursion == Recursion::Root
                    && !request.flag("/X")
                    && !matches_path(&request.masks, &entry.path, &child))
            {
                continue;
            }
            if matches_path(&request.exclude_dirs, &entry.path, &child) {
                directory.excluded_extra_dirs.push(entry);
                continue;
            }
        } else {
            if !request.flag("/X") && !matches_path(&request.masks, &entry.path, &child) {
                continue;
            }
            // In a directory present on both sides, /XF protects a file found
            // only at the destination even if /X includes it in the report.
            if matches_path(&request.exclude_files, &entry.path, &child) {
                directory.excluded_extra_files.push(entry);
                continue;
            }
        }
        directory.extras.push(entry);
    }
    directory.extras.sort_by_cached_key(|entry| {
        entry
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_lowercase()
    });
    directory.create = level == 1
        || request.recursion == Recursion::All
        || directory.files.iter().any(|file| file.action.is_some())
        || directory.children.iter().any(|child| child.create);
    Ok(directory)
}

pub(super) fn entries(
    path: &Path,
    interrupt: Cancellation<'_>,
) -> io::Result<BTreeMap<String, Entry>> {
    let mut entries = BTreeMap::new();
    for item in fs::read_dir(path)? {
        if interrupt.requested() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let item = item?;
        let name = item.file_name().to_string_lossy().to_lowercase();
        if entries.insert(name, Entry::read(item.path())?).is_some() {
            return Err(io::Error::other(format!(
                "Case-insensitive name collision in {}",
                path.display()
            )));
        }
    }
    Ok(entries)
}

fn optional_entry(path: &Path) -> io::Result<Option<Entry>> {
    Ok(
        crate::platform::metadata::existing_entry(path)?.map(|metadata| Entry {
            path: path.to_owned(),
            metadata,
        }),
    )
}

pub(super) fn check_path(path: &Path) -> io::Result<()> {
    for ancestor in path.ancestors() {
        if crate::platform::metadata::path_is_link(ancestor)? {
            return Err(io::Error::other(format!(
                "Refusing to modify through a link: {}",
                ancestor.display()
            )));
        }
    }
    Ok(())
}
