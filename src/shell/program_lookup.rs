//! Program resolution and lookup cache.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::Shell;
#[cfg(unix)]
use crate::filesystem::ShellPaths;

#[derive(Clone, Default)]
pub(super) struct ProgramLookupCache(RefCell<Option<Arc<ProgramSearchSpec>>>);

struct ProgramSearchSpec {
    path: Option<String>,
    pathext: Option<String>,
    directories: Vec<String>,
    extensions: Vec<String>,
}

impl ProgramSearchSpec {
    fn new(path: Option<&str>, pathext: Option<&str>) -> Self {
        let mut extensions = Vec::new();
        for extension in pathext.into_iter().flat_map(|value| value.split(';')) {
            if extension.is_empty() {
                continue;
            }
            let extension = extension.trim_start_matches('.');
            extensions.push(extension.into());
            if extension.bytes().any(|byte| byte.is_ascii_uppercase()) {
                extensions.push(extension.to_ascii_lowercase());
            }
        }
        Self {
            path: path.map(str::to_owned),
            pathext: pathext.map(str::to_owned),
            directories: path
                .into_iter()
                .flat_map(path_segments)
                .map(|entry| entry.into_owned())
                .collect(),
            extensions,
        }
    }

    fn find_with_pathext(&self, path: &Path) -> Option<PathBuf> {
        self.extensions
            .iter()
            .map(|suffix| path.with_extension(suffix))
            .find(|candidate| executable(candidate))
    }

    fn find_at_path(&self, path: PathBuf) -> Option<PathBuf> {
        if executable(&path) {
            Some(path)
        } else if path.extension().is_none() {
            self.find_with_pathext(&path)
        } else {
            None
        }
    }
}

impl Shell {
    fn program_search_spec(&self) -> std::cell::Ref<'_, ProgramSearchSpec> {
        let path = self.env.get("PATH").map(String::as_str);
        let pathext = self.env.get("PATHEXT").map(String::as_str);
        // Cache the parsed PATH and PATHEXT, leaving filesystem lookups live.
        // Compare the inputs on each use so ENDLOCAL restores search rules too.
        let known = self.program_lookup_cache.0.borrow();
        if known
            .as_ref()
            .is_some_and(|spec| spec.path.as_deref() == path && spec.pathext.as_deref() == pathext)
        {
            return std::cell::Ref::map(known, |spec| spec.as_deref().unwrap());
        }
        drop(known);
        self.program_lookup_cache
            .0
            .replace(Some(Arc::new(ProgramSearchSpec::new(path, pathext))));
        std::cell::Ref::map(self.program_lookup_cache.0.borrow(), |spec| {
            spec.as_deref().unwrap()
        })
    }

    pub(super) fn find_program_at_path(&self, name: &str) -> Option<PathBuf> {
        let path = self.paths.resolve_path(name).ok()?;
        if executable(&path) {
            Some(path)
        } else if path.extension().is_none() {
            self.program_search_spec().find_with_pathext(&path)
        } else {
            None
        }
    }

    pub(crate) fn find_program(&self, name: &str) -> Option<PathBuf> {
        if let Some(path) = self.find_program_at_path(name) {
            return Some(path);
        }
        if name.contains(['/', '\\', ':']) {
            return None;
        }
        self.find_program_on_path(name)
    }

    pub(super) fn find_program_on_path(&self, name: &str) -> Option<PathBuf> {
        let spec = self.program_search_spec();
        spec.directories
            .iter()
            .filter_map(|dir| self.paths.resolve_path(dir).ok())
            .find_map(|dir| spec.find_at_path(dir.join(name)))
    }

    pub(crate) fn program_search_dirs(&self) -> Vec<PathBuf> {
        self.program_search_spec()
            .directories
            .iter()
            .filter_map(|entry| self.paths.resolve_path(entry).ok())
            .collect()
    }

    pub(super) fn search_dirs<'a>(&'a self, value: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
        path_segments(value).filter_map(|entry| self.paths.resolve_path(&entry).ok())
    }
}

fn path_segments(value: &str) -> impl Iterator<Item = std::borrow::Cow<'_, str>> {
    #[cfg(unix)]
    let path_segments = value
        .split(';')
        .flat_map(|segment| {
            let count = if ShellPaths::drive_prefix(segment).is_some() {
                1
            } else {
                usize::MAX
            };
            segment.splitn(count, ':')
        })
        .map(std::borrow::Cow::Borrowed);
    #[cfg(windows)]
    let path_segments = std::env::split_paths(value)
        .map(|entry| std::borrow::Cow::Owned(entry.to_string_lossy().into_owned()));
    path_segments
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    if is_batch(path) {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    path.extension().is_some()
}

pub(super) fn is_batch(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_refreshes_after_path_and_pathext_changes_and_scope_unwind() -> std::io::Result<()> {
        let mut shell = Shell::new()?;
        shell.env.insert("PATH".into(), "one;two".into());
        shell.env.insert("PATHEXT".into(), ".BAT".into());
        assert_eq!(shell.program_search_spec().directories, ["one", "two"]);
        assert_eq!(shell.program_search_spec().extensions, ["BAT", "bat"]);

        let saved = shell.env.scope_depth();
        shell.begin_scope(super::super::ExpansionModes {
            extensions: false,
            delayed: false,
        })?;
        shell.env.insert("Path".into(), "three".into());
        shell.env.insert("Pathext".into(), ".CMD".into());
        assert_eq!(shell.program_search_spec().directories, ["three"]);
        assert_eq!(shell.program_search_spec().extensions, ["CMD", "cmd"]);

        shell.unwind_scopes(saved);
        assert_eq!(shell.program_search_spec().directories, ["one", "two"]);
        assert_eq!(shell.program_search_spec().extensions, ["BAT", "bat"]);
        Ok(())
    }
}
