//! Read-only directory pairing and file classification.

use std::collections::BTreeMap;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Local};

use super::options::{Mask, Move, Recursion, Request};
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
    fn select_action(&mut self, request: &Request) {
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
    pub(super) extras: Vec<Entry>,
    pub(super) children: Vec<Directory>,
    pub(super) branch_failures: Vec<BranchFailure>,
}

impl Directory {
    pub(super) fn discover(
        source: &Path,
        destination: &Path,
        request: &Request,
    ) -> io::Result<Self> {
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
        let paths = [resolved(&source.path)?, resolved(destination)?];
        if paths[0].starts_with(&paths[1])
            || paths[1].starts_with(&paths[0])
            || destination_entry.is_some() && same_file(&source.path, destination)?
        {
            return Err(io::Error::other("Source and destination overlap"));
        }
        check_path(destination)?;
        pair(
            source,
            destination.to_owned(),
            destination_entry.is_some(),
            Path::new(""),
            1,
            request,
        )
        .map_err(|failure| failure.error)
    }
}

fn pair(
    source: Entry,
    destination: PathBuf,
    exists: bool,
    relative: &Path,
    level: usize,
    request: &Request,
) -> Result<Directory, BranchFailure> {
    // Both directory snapshots must succeed before classifying extras.
    // An unreadable source must never be mistaken for an empty source during purge.
    let sources = entries(&source.path).map_err(|error| BranchFailure {
        path: source.path.clone(),
        error,
    })?;
    let mut targets = if exists {
        entries(&destination).map_err(|error| BranchFailure {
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
        extras: Vec::new(),
        children: Vec::new(),
        branch_failures: Vec::new(),
    };
    let descend = request.recursion != Recursion::Root && level < request.levels;
    for (key, source) in sources {
        let previous = targets.remove(&key);
        let name = source.path.file_name().unwrap();
        let child = relative.join(name);
        let target = previous.as_ref().map_or_else(
            || directory.destination.join(name),
            |entry| entry.path.clone(),
        );
        let source_is_dir = source.metadata.is_dir();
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
            if matches(&request.exclude_dirs, &source.path, &child) {
                continue;
            }
            let mut previous = previous;
            let mut blocked = false;
            if let Some(entry) = previous.as_ref()
                && (!entry.metadata.is_dir() || entry.is_link())
            {
                let selected = matches(&request.masks, &entry.path, &child)
                    && !matches(&request.exclude_files, &entry.path, &child);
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
                    // The destination file is outside the file mask. Stock can
                    // still attempt to descend into the selected source directory.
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
                ) {
                    Ok(mut subtree) => {
                        subtree.blocked = blocked;
                        if subtree.create || subtree.exists || request.moving == Move::Tree {
                            directory.children.push(subtree);
                        }
                    }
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
                let excluded = matches(&request.exclude_dirs, &entry.path, &child);
                if level >= request.levels && !planned.source.is_link() {
                    planned.previous = None;
                    planned.class = Class::New;
                    planned.depth_blocked = true;
                } else if !excluded
                    && !planned.selected
                    && level < request.levels
                    && (request.recursion != Recursion::Root
                        || request.flag("/X")
                        || matches(&request.masks, &entry.path, &child))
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
    for (key, entry) in targets {
        if level == 1 && request.purge && key == "system volume information" {
            continue;
        }
        let child = relative.join(entry.path.file_name().unwrap());
        if entry.metadata.is_dir() {
            // Stock only considers directories inside the requested depth.
            // A top-level file search also applies its masks to extra directory names.
            if level >= request.levels
                || (request.recursion == Recursion::Root
                    && !request.flag("/X")
                    && !matches(&request.masks, &entry.path, &child))
            {
                continue;
            }
            if matches(&request.exclude_dirs, &entry.path, &child) {
                directory.excluded_extra_dirs.push(entry);
                continue;
            }
        } else if !request.flag("/X")
            && (!matches(&request.masks, &entry.path, &child)
                || matches(&request.exclude_files, &entry.path, &child))
        {
            continue;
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

fn file(
    source: Entry,
    destination: PathBuf,
    previous: Option<Entry>,
    relative: &Path,
    request: &Request,
) -> io::Result<File> {
    let selected = matches(&request.masks, &source.path, relative)
        && !matches(&request.exclude_files, &source.path, relative)
        && !request.min_size.is_some_and(|size| source.len() < size)
        && !request.max_size.is_some_and(|size| source.len() > size)
        && date_in_range(source.metadata.modified(), request.max_age, request.min_age)?
        && date_in_range(
            source.metadata.accessed(),
            request.max_access,
            request.min_access,
        )?;
    #[cfg(windows)]
    let selected = {
        use std::os::windows::fs::MetadataExt;
        let attributes = source.metadata.file_attributes();
        selected
            && (request.include_attributes == 0 || attributes & request.include_attributes != 0)
            && attributes & request.exclude_attributes == 0
    };
    // Classification describes the source and destination pair. Selection
    // controls the action independently, so reporting can retain the class.
    let class = classify(&source, previous.as_ref(), request)?;
    let mut planned = File {
        source,
        destination,
        previous,
        class,
        selected,
        action: None,
        depth_blocked: false,
    };
    planned.select_action(request);
    Ok(planned)
}

fn classify(source: &Entry, destination: Option<&Entry>, request: &Request) -> io::Result<Class> {
    let Some(destination) = destination else {
        return Ok(Class::New);
    };
    if source.metadata.is_dir() != destination.metadata.is_dir()
        || destination.is_link()
        || source.metadata.is_file() != destination.metadata.is_file()
    {
        return Ok(Class::Mismatch);
    }
    let source_time = source.metadata.modified()?;
    let destination_time = destination.metadata.modified()?;
    let difference = source_time
        .duration_since(destination_time)
        .unwrap_or_else(|error| error.duration());
    let same_time = difference.is_zero()
        || (request.flag("/FFT") && difference.as_secs() < 2)
        || (request.flag("/DST") && difference.as_secs() == 3600);
    Ok(if !same_time {
        if source_time > destination_time {
            Class::Newer
        } else {
            Class::Older
        }
    } else if source.len() != destination.len() {
        Class::Changed
    } else if file_attributes(&source.metadata) != file_attributes(&destination.metadata) {
        Class::Tweaked
    } else {
        Class::Same
    })
}

#[cfg(windows)]
fn file_attributes(metadata: &Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes()
}

#[cfg(unix)]
fn file_attributes(metadata: &Metadata) -> bool {
    metadata.permissions().readonly()
}

fn date_in_range(
    time: io::Result<SystemTime>,
    oldest: Option<chrono::NaiveDate>,
    newest: Option<chrono::NaiveDate>,
) -> io::Result<bool> {
    if oldest.is_none() && newest.is_none() {
        return Ok(true);
    }
    let date = DateTime::<Local>::from(time?).date_naive();
    Ok(oldest.is_none_or(|limit| date >= limit) && newest.is_none_or(|limit| date <= limit))
}

fn matches(masks: &[Mask], path: &Path, relative: &Path) -> bool {
    let filename = path.file_name().unwrap().to_string_lossy().to_lowercase();
    let relative = relative.to_string_lossy().replace('\\', "/").to_lowercase();
    let absolute = path.to_string_lossy().replace('\\', "/").to_lowercase();
    masks
        .iter()
        .any(|mask| mask.matches(&filename, &relative, &absolute))
}

pub(super) fn entries(path: &Path) -> io::Result<BTreeMap<String, Entry>> {
    let mut entries = BTreeMap::new();
    for item in fs::read_dir(path)? {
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
    match Entry::read(path.to_owned()) {
        Ok(entry) => Ok(Some(entry)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn check_path(path: &Path) -> io::Result<()> {
    for ancestor in path.ancestors() {
        if optional_entry(ancestor)?.is_some_and(|entry| entry.is_link()) {
            return Err(io::Error::other(format!(
                "Refusing to modify through a link: {}",
                ancestor.display()
            )));
        }
    }
    Ok(())
}

fn resolved(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(error);
            };
            Ok(resolved(parent)?.join(name))
        }
        result => result,
    }
}
