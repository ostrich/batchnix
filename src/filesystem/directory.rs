//! DOS path selection and the host metadata used by file commands.

use std::{
    cell::OnceCell,
    fs, io,
    path::{Path, PathBuf},
};

use super::{ShellPaths, Wildcard, WildcardMode, has_wildcards};

struct Entry {
    entry: fs::DirEntry,
    folded: OnceCell<String>,
}

impl Entry {
    fn folded(&self) -> &str {
        self.folded
            .get_or_init(|| self.entry.file_name().to_string_lossy().to_lowercase())
    }
}

pub(crate) struct Directory {
    path: PathBuf,
    entries: OnceCell<Vec<Entry>>,
}

impl Directory {
    pub(crate) fn new(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
            entries: OnceCell::new(),
        }
    }

    fn load(&self, optional: bool) -> io::Result<&[Entry]> {
        if let Some(entries) = self.entries.get() {
            return Ok(entries);
        }
        let entries = match self.path.read_dir() {
            Ok(read) => read
                .map(|entry| {
                    Ok(Entry {
                        entry: entry?,
                        folded: OnceCell::new(),
                    })
                })
                .collect::<io::Result<_>>()?,
            Err(error) if optional && error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        Ok(self.entries.get_or_init(|| entries))
    }

    /// Native DOS queries preserve Windows search order and short-alias matches.
    /// The portable matcher orders the cached entries by folded filename.
    pub(crate) fn matches(&self, pattern: &Wildcard) -> io::Result<Vec<PathBuf>> {
        #[cfg(windows)]
        if let Some(mask) = pattern.native_pattern() {
            return crate::platform::windows_fs::matching_files(&self.path, mask);
        }
        self.matches_any(std::slice::from_ref(pattern))
    }

    pub(crate) fn matches_any(&self, patterns: &[Wildcard]) -> io::Result<Vec<PathBuf>> {
        let mut entries: Vec<_> = self
            .load(true)?
            .iter()
            .filter(|entry| {
                patterns
                    .iter()
                    .any(|pattern| pattern.matches(entry.folded()))
            })
            .collect();
        entries.sort_by(|a, b| a.folded().cmp(b.folded()));
        Ok(entries
            .into_iter()
            .map(|entry| entry.entry.path())
            .collect())
    }
}

pub(crate) fn directory_matches(directory: &Path, pattern: &Wildcard) -> io::Result<Vec<PathBuf>> {
    Directory::new(directory).matches(pattern)
}

pub(crate) fn expand_operand(
    paths: &ShellPaths,
    arg: &str,
    mode: WildcardMode,
) -> io::Result<Vec<PathBuf>> {
    if arg.eq_ignore_ascii_case("nul") {
        return Ok(vec![PathBuf::from(if cfg!(windows) {
            "NUL"
        } else {
            "/dev/null"
        })]);
    }
    if !has_wildcards(arg) {
        let path = paths.resolve_path(arg)?;
        return Ok(if path.exists() {
            vec![long_filename(path)]
        } else {
            Vec::new()
        });
    }
    let (directory, pattern) = parent_pattern(arg);
    directory_matches(
        &paths.resolve_path(directory)?,
        &Wildcard::new(pattern, mode),
    )
}

/// Recover the final component when a Windows operand uses a short alias.
/// A failed spelling lookup leaves the original path usable for direct I/O.
pub(crate) fn long_filename(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if let Some((directory, name)) = path.parent().zip(path.file_name())
        && let Some(name) = name.to_str()
        && !name.contains([':', '*', '?'])
        && let Ok(matches) = crate::platform::windows_fs::matching_files(directory, name)
        && let Some(actual) = matches.into_iter().next()
        && !actual
            .file_name()
            .unwrap_or_default()
            .eq_ignore_ascii_case(name)
    {
        return actual;
    }
    path
}

pub(crate) fn parent_pattern(arg: &str) -> (&str, &str) {
    let split = arg.rfind(['/', '\\', ':']).map_or(0, |i| i + 1);
    arg.split_at(split)
}

pub(crate) fn matched_operand_name(operand: &str, path: &Path) -> String {
    let (parent, pattern) = parent_pattern(operand);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if has_wildcards(pattern) || (cfg!(windows) && !name.eq_ignore_ascii_case(pattern)) {
        format!("{parent}{name}")
    } else {
        operand.to_owned()
    }
}

pub(crate) fn walk(
    path: &Path,
    visit: &mut impl FnMut(&Path, &Directory) -> io::Result<()>,
) -> io::Result<()> {
    walk_filtered(path, |_| true, visit)
}

pub(crate) fn walk_filtered(
    path: &Path,
    mut include: impl FnMut(&Path) -> bool,
    visit: &mut impl FnMut(&Path, &Directory) -> io::Result<()>,
) -> io::Result<()> {
    walk_until(path, &mut include, &mut |path, listing| {
        visit(path, listing)?;
        Ok(None::<()>)
    })
    .map(|_| ())
}

/// Visit one snapshot at a time and let a loop body exit traversal early.
pub(crate) fn walk_until<T>(
    path: &Path,
    mut include: impl FnMut(&Path) -> bool,
    visit: &mut impl FnMut(&Path, &Directory) -> io::Result<Option<T>>,
) -> io::Result<Option<T>> {
    let mut pending = vec![path.to_owned()];
    while let Some(directory) = pending.pop() {
        if !include(&directory) {
            continue;
        }
        let listing = Directory::new(&directory);
        let entries = listing.load(false)?;
        if let Some(value) = visit(&directory, &listing)? {
            return Ok(Some(value));
        }
        let mut children = Vec::new();
        for Entry { entry, .. } in entries {
            if entry.file_type()?.is_dir() {
                children.push(entry.path());
            }
        }
        children.sort_unstable();
        pending.extend(children.into_iter().rev());
    }
    Ok(None)
}
