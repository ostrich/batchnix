//! Unix startup configuration. Resolve names at execution time so that a
//! script's PATH changes also apply to configured native programs.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

#[derive(Default)]
pub(super) struct Config<'a> {
    pub file: Option<&'a str>,
    pub disabled: bool,
    pub overrides: Vec<&'a str>,
}

type Mappings = BTreeMap<String, String>;

impl Config<'_> {
    pub fn load(self) -> io::Result<Mappings> {
        let mut mappings = Mappings::new();
        match (self.file, self.disabled) {
            (Some(_), true) => return Err(io::Error::other("--config conflicts with --no-config")),
            (Some(file), false) => read(Path::new(file), true, &mut mappings)?,
            (None, false) => {
                read(Path::new("/etc/batchnix.toml"), false, &mut mappings)?;
                if let Some(path) = user_config() {
                    read(&path, false, &mut mappings)?;
                }
            }
            (None, true) => {}
        }
        for assignment in self.overrides {
            let (name, target) = assignment
                .split_once('=')
                .ok_or_else(|| io::Error::other("Expected --exe NAME.exe=PROGRAM"))?;
            mappings.insert(key(name)?, program(target)?);
        }
        Ok(mappings)
    }
}

fn user_config() -> Option<PathBuf> {
    // Never trust a relative XDG path from a script's working directory.
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            env::home_dir()
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".config"))
        })
        .map(|dir| dir.join("batchnix").join("batchnix.toml"))
}

fn read(path: &Path, required: bool, mappings: &mut Mappings) -> io::Result<()> {
    let result = match fs::read_to_string(path) {
        Err(e) if !required && e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => Err(e),
        Ok(text) => merge(&text, mappings),
    };
    result.map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))
}

fn merge(text: &str, mappings: &mut Mappings) -> io::Result<()> {
    let document = toml_edit::Document::parse(text).map_err(io::Error::other)?;
    for (section, item) in document.as_table() {
        if section != "executables" {
            return Err(io::Error::other(format!(
                "Unknown configuration key {section:?}"
            )));
        }
        let entries = item
            .as_table_like()
            .ok_or_else(|| io::Error::other("Expected an [executables] table"))?;
        let mut seen = HashSet::new();
        for (name, value) in entries.iter() {
            let name = key(name)?;
            if !seen.insert(name.clone()) {
                return Err(io::Error::other(format!("Duplicate mapping for {name}")));
            }
            if value.as_bool() == Some(false) {
                mappings.remove(&name);
            } else if let Some(target) = value.as_str() {
                mappings.insert(name, program(target)?);
            } else {
                return Err(io::Error::other(format!(
                    "Expected a program name or false for {name}"
                )));
            }
        }
    }
    Ok(())
}

fn key(name: &str) -> io::Result<String> {
    let folded = name.to_ascii_lowercase();
    if folded.len() <= 4
        || !folded.ends_with(".exe")
        || name.contains(['/', '\\', ':', '=', '*', '?', '"', '\0'])
    {
        return Err(io::Error::other(format!(
            "Expected a bare .exe name, got {name:?}"
        )));
    }
    Ok(folded)
}

fn program(target: &str) -> io::Result<String> {
    let path = Path::new(target);
    if target.trim().is_empty()
        || target.contains('\0')
        || path.file_name().is_none()
        || (!path.is_absolute() && target.contains(['/', '\\', ':']))
    {
        return Err(io::Error::other(format!(
            "Expected a program name or absolute path, got {target:?}"
        )));
    }
    Ok(target.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_entries_override_or_remove_package_defaults() -> io::Result<()> {
        let mut mappings = Mappings::new();
        merge(include_str!("../../batchnix.toml"), &mut mappings)?;
        assert_eq!(mappings["curl.exe"], "curl");
        assert_eq!(mappings["tar.exe"], "bsdtar");
        assert_eq!(mappings["git.exe"], "git");
        merge(
            r#"[executables]
            "CURL.EXE" = "/opt/my tools/curl"
            "tar.exe" = false
        "#,
            &mut mappings,
        )?;
        assert_eq!(mappings["curl.exe"], "/opt/my tools/curl");
        assert!(!mappings.contains_key("tar.exe"));
        assert_eq!(mappings["git.exe"], "git");
        Ok(())
    }
}
