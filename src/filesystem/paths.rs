//! Logical drives and host path resolution.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::{fmt, io};

/// Resolve links in an existing prefix even when the final directories
/// have not been created. Both recursive copy commands check overlap
/// before making any changes to the destination.
pub(crate) fn resolved(path: &Path) -> io::Result<PathBuf> {
    let mut prefix = path;
    let mut missing = Vec::new();
    loop {
        match prefix.canonicalize() {
            Ok(mut root) => {
                root.extend(missing.into_iter().rev());
                return Ok(root);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let (Some(parent), Some(name)) = (prefix.parent(), prefix.file_name()) else {
                    return Err(error);
                };
                missing.push(name);
                prefix = parent;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Keep the spelling used by the editor or shell for display. Resolve links
/// once, when a script loads or a breakpoint is set, even for a future file.
#[derive(Clone, PartialEq)]
pub(crate) struct ScriptPath {
    original: PathBuf,
    resolved: Option<PathBuf>,
}

impl ScriptPath {
    pub(crate) fn new(path: impl Into<PathBuf>) -> Self {
        let original = path.into();
        // A bare name can match in any directory. Mapped DOS paths on
        // Unix have meaning only to the shell that loaded the script.
        let resolved = if original.is_absolute() {
            resolved(&original).ok()
        } else {
            None
        };
        Self { original, resolved }
    }

    pub(crate) fn as_path(&self) -> &Path {
        &self.original
    }

    pub(crate) fn matches_name(&self, name: &OsStr) -> bool {
        same_spelling(self.original.as_os_str(), name)
    }

    // Keep exact paths distinct in source history. A breakpoint can match
    // either spelling, including the original if a link has been replaced.
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.matches_name(other.original.as_os_str())
            || self
                .resolved
                .as_ref()
                .zip(other.resolved.as_ref())
                .is_some_and(|(a, b)| same_spelling(a.as_os_str(), b.as_os_str()))
    }
}

fn same_spelling(left: &OsStr, right: &OsStr) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

impl fmt::Debug for ScriptPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.original.fmt(f)
    }
}

#[derive(Clone)]
struct Drive {
    substituted: bool,
    root: PathBuf,
    relative_working_dir: PathBuf,
}

#[derive(Clone)]
pub struct ShellPaths {
    drives: BTreeMap<char, Drive>,
    active_mapped_drive: Option<char>,
    native_working_dir: PathBuf,
    #[cfg(windows)]
    native_drives: BTreeMap<char, PathBuf>,
}

impl ShellPaths {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            drives: BTreeMap::new(),
            active_mapped_drive: None,
            native_working_dir: std::env::current_dir()?,
            #[cfg(windows)]
            native_drives: BTreeMap::new(),
        })
    }

    pub fn map_drive(&mut self, mapping: &str) -> io::Result<()> {
        let (letter, path) = mapping
            .split_once('=')
            .ok_or_else(|| io::Error::other("Expected --drive C=/absolute/path"))?;
        let letter = letter.to_ascii_uppercase();
        let Some(drive) = letter
            .chars()
            .next()
            .filter(|c| c.is_ascii_alphabetic() && letter.len() == 1)
        else {
            return Err(io::Error::other("Invalid drive letter"));
        };
        let path = Path::new(path);
        if cfg!(windows) || !path.is_absolute() {
            return Err(io::Error::other(
                "Drive mappings require an absolute Unix directory",
            ));
        }
        let root = path.canonicalize()?;
        if !root.is_dir() || self.drives.contains_key(&drive) {
            return Err(io::Error::other("Invalid or duplicate drive mapping"));
        }
        let base = self.native_working_dir.canonicalize()?;
        let relative_working_dir = base.strip_prefix(&root).unwrap_or(Path::new("")).to_owned();
        let active_depth = self
            .active_mapped_drive
            .map(|id| self.drives[&id].root.components().count())
            .unwrap_or(0);
        if base.starts_with(&root) && root.components().count() > active_depth {
            self.active_mapped_drive = Some(drive);
        }
        self.drives.insert(
            drive,
            Drive {
                substituted: false,
                root,
                relative_working_dir,
            },
        );
        Ok(())
    }

    pub(crate) fn substitutions(&self) -> impl Iterator<Item = (char, &Path)> {
        self.drive_mappings()
            .filter(|(id, _)| self.drives[id].substituted)
    }

    pub(crate) fn can_remove(&self, id: char) -> bool {
        self.active_mapped_drive != Some(id) && self.drives.get(&id).is_some_and(|d| d.substituted)
    }

    pub(crate) fn substitute(&mut self, id: char, root: Option<&Path>) -> io::Result<()> {
        if let Some(root) = root {
            ensure_directory(root)?;
            if self.drives.contains_key(&id)
                || (cfg!(windows) && Path::new(&format!("{id}:\\")).exists())
            {
                return Err(io::Error::other("Drive already in use"));
            }
            self.drives.insert(
                id,
                Drive {
                    root: root.to_owned(),
                    relative_working_dir: PathBuf::new(),
                    substituted: true,
                },
            );
        } else if self.can_remove(id) {
            self.drives.remove(&id);
        } else {
            return Err(io::Error::other("Invalid drive"));
        }
        Ok(())
    }

    pub(crate) fn drive_mappings(&self) -> impl Iterator<Item = (char, &Path)> {
        self.drives
            .iter()
            .map(|(&id, drive)| (id, drive.root.as_path()))
    }

    pub fn host_working_dir(&self) -> PathBuf {
        self.active_mapped_drive
            .map(|id| {
                self.drives[&id]
                    .root
                    .join(&self.drives[&id].relative_working_dir)
            })
            .unwrap_or_else(|| self.native_working_dir.clone())
    }

    pub fn display_working_dir(&self) -> String {
        self.active_mapped_drive
            .map(|id| self.display_drive_working_dir(id))
            .unwrap_or_else(|| self.native_working_dir.display().to_string())
    }

    pub fn display_path(&self, path: &Path) -> String {
        if let Some((id, drive)) = self
            .drives
            .iter()
            .filter(|(_, drive)| path.starts_with(&drive.root))
            .max_by_key(|(_, drive)| drive.root.components().count())
        {
            let tail = path
                .strip_prefix(&drive.root)
                .unwrap()
                .to_string_lossy()
                .replace('/', "\\");
            return format!("{id}:\\{tail}");
        }
        path.display().to_string()
    }

    pub fn display_drive_working_dir(&self, id: char) -> String {
        let tail = self
            .drives
            .get(&id)
            .map(|drive| {
                drive
                    .relative_working_dir
                    .to_string_lossy()
                    .replace('/', "\\")
            })
            .unwrap_or_default();
        format!("{id}:\\{tail}")
    }

    pub fn drive_prefix(text: &str) -> Option<(char, &str)> {
        let bytes = text.as_bytes();
        (bytes.first().is_some_and(u8::is_ascii_alphabetic) && bytes.get(1) == Some(&b':'))
            .then(|| (char::from(bytes[0]).to_ascii_uppercase(), &text[2..]))
    }

    pub fn switch_drive(&mut self, drive: char) -> io::Result<()> {
        if self.drives.contains_key(&drive) {
            self.active_mapped_drive = Some(drive);
            return Ok(());
        }
        if cfg!(windows) {
            return self.change_working_dir(&format!("{drive}:"), true);
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Drive is not mapped",
        ))
    }

    /// Program lookup adds the filename after resolving the directory.
    /// On a mapped drive, check its spelling too, just as we would if
    /// the user had typed the full path.
    pub(crate) fn lookup_candidate(&self, path: PathBuf) -> io::Result<PathBuf> {
        if self
            .drives
            .values()
            .any(|drive| path.starts_with(&drive.root))
            && let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        {
            return Ok(parent.join(match_entry_case(parent, name)?));
        }
        Ok(path)
    }

    /// Read the directory once while trying extensions like .EXE and .CMD.
    /// Keep only names with the requested stem. The next command gets a
    /// fresh listing so it can find programs created in the meantime.
    pub(crate) fn extension_candidates<'a>(
        &self,
        path: &'a Path,
        extensions: &'a [String],
    ) -> impl Iterator<Item = PathBuf> + 'a {
        let names = if self
            .drives
            .values()
            .any(|drive| path.starts_with(&drive.root))
            && let (Some(parent), Some(stem)) = (path.parent(), path.file_name())
            && let Ok(entries) = parent.read_dir()
        {
            let stem = stem.to_string_lossy().to_lowercase();
            Some(
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.file_name())
                    .filter(|name| name.to_string_lossy().to_lowercase().starts_with(&stem))
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        // One wildcard search costs more than a single metadata query,
        // but avoids a series of misses for long PATHEXT lists. Mapped
        // drives already have a listing with their own case matching rules.
        #[cfg(windows)]
        let extensions = if names.is_none()
            && extensions.len() >= 6
            && extensions
                .iter()
                .all(|ext| !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
            && crate::platform::windows_fs::missing_program_stem(path)
        {
            &[]
        } else {
            extensions
        };
        extensions.iter().filter_map(move |suffix| {
            let candidate = path.with_extension(suffix);
            if let Some(entries) = &names {
                let name =
                    preferred_spelling(candidate.file_name()?, entries.iter().cloned().map(Ok))
                        .ok()?;
                return Some(candidate.with_file_name(name));
            }
            Some(candidate)
        })
    }

    pub fn resolve_path(&self, text: &str) -> io::Result<PathBuf> {
        if let Some((id, relative)) = self.mapped_path(text)? {
            return Ok(self.drives[&id].root.join(relative));
        }
        #[cfg(windows)]
        {
            if let Some((drive, rest)) = Self::drive_prefix(text) {
                let root = PathBuf::from(format!("{drive}:\\"));
                let base = if rest.starts_with(['\\', '/']) {
                    root
                } else if self.current_native_drive() == Some(drive) {
                    self.native_working_dir.clone()
                } else {
                    self.native_drives.get(&drive).cloned().unwrap_or(root)
                };
                return Ok(base.join(rest.trim_start_matches(['\\', '/'])));
            }
            Ok(self.native_working_dir.join(text))
        }
        #[cfg(not(windows))]
        Ok(self.host_working_dir().join(text.replace('\\', "/")))
    }

    /// Look up each part of the path without regard to case. If both
    /// `Data` and `data` exist, prefer the spelling the user supplied.
    pub(crate) fn resolve_case_insensitive(&self, text: &str) -> io::Result<PathBuf> {
        let path = self.resolve_path(text)?;
        #[cfg(unix)]
        if let Err(error) = path.symlink_metadata()
            && error.kind() == io::ErrorKind::NotFound
        {
            let mut resolved = PathBuf::new();
            for component in path.components() {
                match component {
                    Component::Normal(name) => {
                        resolved.push(match_entry_case(&resolved, name)?);
                    }
                    _ => resolved.push(component.as_os_str()),
                }
            }
            return Ok(resolved);
        }
        Ok(path)
    }

    fn mapped_path(&self, text: &str) -> io::Result<Option<(char, PathBuf)>> {
        if text.starts_with('/')
            || (cfg!(windows)
                && (text.starts_with("\\\\")
                    || Self::drive_prefix(text)
                        .is_some_and(|(id, _)| !self.drives.contains_key(&id))))
        {
            return Ok(None);
        }
        if text.starts_with("\\\\") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "UNC paths require Windows",
            ));
        }
        let (id, text) = match Self::drive_prefix(text) {
            Some(pair) => pair,
            None => match self.active_mapped_drive {
                Some(id) => (id, text),
                None => return Ok(None),
            },
        };
        let drive = self
            .drives
            .get(&id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Drive is not mapped"))?;
        let mut relative = if text.starts_with(['\\', '/']) {
            PathBuf::new()
        } else {
            drive.relative_working_dir.clone()
        };
        let translated = text.replace('\\', "/");
        for part in Path::new(&translated).components() {
            match part {
                // At the root of a mapped drive, `..` stays at the root.
                // Resolve it here so it can't select the host directory above it.
                Component::ParentDir => {
                    relative.pop();
                }
                Component::Normal(name) => {
                    relative.push(match_entry_case(&drive.root.join(&relative), name)?)
                }
                _ => {}
            }
        }
        Ok(Some((id, relative)))
    }

    #[cfg(windows)]
    fn current_native_drive(&self) -> Option<char> {
        Self::drive_prefix(&self.native_working_dir.to_string_lossy()).map(|(id, _)| id)
    }

    pub fn change_working_dir(&mut self, text: &str, switch_active_drive: bool) -> io::Result<()> {
        if let Some((id, relative)) = self.mapped_path(text)? {
            let drive = self.drives.get_mut(&id).unwrap();
            ensure_directory(&drive.root.join(&relative))?;
            drive.relative_working_dir = relative;
            if switch_active_drive {
                self.active_mapped_drive = Some(id);
            }
            return Ok(());
        }
        let path = self.resolve_path(text)?;
        ensure_directory(&path)?;
        #[cfg(windows)]
        {
            let destination = std::path::absolute(&path)?;
            if let Some((id, _)) = Self::drive_prefix(&destination.to_string_lossy()) {
                self.native_drives.insert(id, destination.clone());
                if !switch_active_drive && self.current_native_drive() != Some(id) {
                    return Ok(());
                }
            }
            self.native_working_dir = destination;
        }
        #[cfg(not(windows))]
        {
            self.native_working_dir = path.canonicalize()?;
        }
        self.active_mapped_drive = None;
        Ok(())
    }
}

fn ensure_directory(path: &Path) -> io::Result<()> {
    match path.metadata() {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "The directory name is invalid.",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "The system cannot find the path specified.",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "The directory name is invalid.",
        )),
        Err(error) => Err(error),
    }
}

fn match_entry_case(directory: &Path, name: &std::ffi::OsStr) -> io::Result<std::ffi::OsString> {
    // A case-insensitive filesystem may open `docs` when the directory
    // is named `Docs`. Read the stored name so CD prints `Docs`.
    let entries = match directory.read_dir() {
        Ok(entries) => entries,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(name.to_owned());
        }
        Err(error)
            if error.kind() == io::ErrorKind::PermissionDenied
                && directory.join(name).symlink_metadata().is_ok() =>
        {
            return Ok(name.to_owned());
        }
        Err(error) => return Err(error),
    };
    preferred_spelling(
        name,
        entries.map(|item| item.map(|entry| entry.file_name())),
    )
}

fn preferred_spelling(
    name: &std::ffi::OsStr,
    entries: impl Iterator<Item = io::Result<std::ffi::OsString>>,
) -> io::Result<std::ffi::OsString> {
    let folded = name.to_str().map(str::to_lowercase);
    let mut found = None;
    let mut ambiguous = false;
    for entry in entries {
        let entry = entry?;
        if entry == name {
            return Ok(entry);
        }
        if folded
            .as_ref()
            .zip(entry.to_str())
            .is_some_and(|(folded, candidate)| {
                if candidate.is_ascii() {
                    candidate.eq_ignore_ascii_case(folded)
                } else {
                    candidate.to_lowercase() == *folded
                }
            })
        {
            ambiguous |= found.replace(entry).is_some();
        }
    }
    if ambiguous {
        return Err(io::Error::other(format!(
            "Ambiguous mapped path component: {}",
            name.to_string_lossy()
        )));
    }
    Ok(found.unwrap_or_else(|| name.to_owned()))
}
