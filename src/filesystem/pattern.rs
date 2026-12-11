//! DOS masks evaluated against entries in a traversal.

use super::{ShellPaths, Wildcard, WildcardMode};
use std::{io, path::Path};

enum Scope {
    Name,
    Relative,
    Absolute,
}

pub(crate) struct PathPattern {
    text: String,
    scope: Scope,
    wildcard: Wildcard,
}

impl PathPattern {
    pub(crate) fn new(paths: &ShellPaths, text: String) -> io::Result<Self> {
        // Resolve logical drives once, leaving wildcard components intact.
        // Reports and saved jobs must retain the user's original spelling.
        let (scope, pattern) =
            if ShellPaths::drive_prefix(&text).is_some() || text.starts_with(['\\', '/']) {
                (
                    Scope::Absolute,
                    paths.resolve_path(&text)?.to_string_lossy().into_owned(),
                )
            } else if text.contains(['\\', '/']) {
                (Scope::Relative, text.clone())
            } else {
                (Scope::Name, text.clone())
            };
        let wildcard = Wildcard::new(&pattern.replace('\\', "/"), WildcardMode::Dos);
        Ok(Self {
            text,
            scope,
            wildcard,
        })
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

/// Fold each spelling at most once, skipping full paths for name-only lists.
pub(crate) fn matches_path(patterns: &[PathPattern], absolute: &Path, relative: &Path) -> bool {
    let (mut name, mut rel, mut abs) = (None, None, None);
    let fold = |path: &Path| path.to_string_lossy().replace('\\', "/").to_lowercase();
    patterns.iter().any(|pattern| {
        let candidate = match pattern.scope {
            Scope::Name => name.get_or_insert_with(|| {
                absolute
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase()
            }),
            Scope::Relative => rel.get_or_insert_with(|| fold(relative)),
            Scope::Absolute => abs.get_or_insert_with(|| fold(absolute)),
        };
        pattern.wildcard.matches(candidate)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_use_their_own_path_scope() -> io::Result<()> {
        let paths = ShellPaths::new()?;
        let relative = Path::new("Sub/File.txt");
        let absolute = paths.resolve_path("tree")?.join(relative);
        let native = absolute.with_file_name("*.TXT");
        for text in ["*.txt", r"sub\F*.txt", native.to_str().unwrap()] {
            let mask = PathPattern::new(&paths, text.into())?;
            assert_eq!(mask.text(), text);
            assert!(matches_path(&[mask], &absolute, relative));
        }
        let other = PathPattern::new(&paths, "tree/sub/*".into())?;
        assert!(!matches_path(&[other], &absolute, relative));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn drive_patterns_match_host_entries() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let mut paths = ShellPaths::new()?;
        paths.map_drive(&format!("Q={}", root.path().display()))?;
        let mask = PathPattern::new(&paths, r"Q:\*\*.TXT".into())?;
        let path = root.path().canonicalize()?.join("tree/file.txt");
        assert!(matches_path(&[mask], &path, Path::new("file.txt")));
        Ok(())
    }
}
