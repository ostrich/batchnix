//! Load startup settings in order, relative to the file that defines them.

#[cfg(unix)]
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

#[derive(Default)]
pub(super) struct Options<'a> {
    pub file: Option<&'a str>,
    pub disabled: bool,
    #[cfg(unix)]
    pub overrides: Vec<&'a str>,
}

#[derive(Default)]
pub(super) struct Config {
    pub startup: Vec<PathBuf>,
    #[cfg(unix)]
    pub mappings: BTreeMap<String, String>,
}

impl Options<'_> {
    pub fn load(self) -> io::Result<Config> {
        let mut config = Config::default();
        match (self.file, self.disabled) {
            (Some(_), true) => return Err(io::Error::other("--config conflicts with --no-config")),
            (Some(file), false) => config.read(&std::path::absolute(file)?, true)?,
            (None, false) => {
                #[cfg(unix)]
                config.read(Path::new("/etc/batchnix.toml"), false)?;
                if let Some(path) = user_config() {
                    config.read(&path, false)?;
                }
            }
            (None, true) => {}
        }
        #[cfg(unix)]
        for assignment in self.overrides {
            let (name, target) = assignment
                .split_once('=')
                .ok_or_else(|| io::Error::other("Expected --exe NAME.exe=PROGRAM"))?;
            config.mappings.insert(key(name)?, program(target)?);
        }
        Ok(config)
    }
}

fn user_config() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(unix)]
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().map(|p| p.join(".config")));
    // Never discover configuration relative to the working directory.
    base.filter(|p| p.is_absolute())
        .map(|dir| dir.join("batchnix").join("batchnix.toml"))
}

impl Config {
    fn read(&mut self, path: &Path, required: bool) -> io::Result<()> {
        let result = match fs::read_to_string(path) {
            Err(e) if !required && e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => Err(e),
            Ok(text) => self.merge(path, &text),
        };
        result.map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))
    }

    fn merge(&mut self, path: &Path, text: &str) -> io::Result<()> {
        let document = toml_edit::Document::parse(text).map_err(io::Error::other)?;
        for (section, item) in document.as_table() {
            let entries = item
                .as_table_like()
                .ok_or_else(|| io::Error::other(format!("Expected an [{section}] table")))?;
            match section {
                "interactive" => self.merge_interactive(path, entries)?,
                "executables" => {
                    #[cfg(unix)]
                    self.merge_mappings(entries)?;
                }
                _ => {
                    return Err(io::Error::other(format!(
                        "Unknown configuration key {section:?}"
                    )));
                }
            }
        }
        Ok(())
    }

    fn merge_interactive(
        &mut self,
        path: &Path,
        entries: &dyn toml_edit::TableLike,
    ) -> io::Result<()> {
        for (name, value) in entries.iter() {
            if name != "startup" {
                return Err(io::Error::other(format!(
                    "Unknown interactive setting {name:?}"
                )));
            }
            // A user may explicitly opt out of the system script. Otherwise
            // run both in load order so the user can override individual settings.
            if value.as_bool() == Some(false) {
                self.startup.clear();
                continue;
            }
            let script = value
                .as_str()
                .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
                .ok_or_else(|| io::Error::other("Expected a startup path or false"))?;
            let directory = path
                .parent()
                .ok_or_else(|| io::Error::other("Invalid configuration path"))?;
            let resolved = directory.join(script);
            if !resolved.is_absolute() {
                return Err(io::Error::other("Invalid startup path"));
            }
            self.startup.push(resolved);
        }
        Ok(())
    }

    #[cfg(unix)]
    fn merge_mappings(&mut self, entries: &dyn toml_edit::TableLike) -> io::Result<()> {
        let mut seen = HashSet::new();
        for (name, value) in entries.iter() {
            let name = key(name)?;
            if !seen.insert(name.clone()) {
                return Err(io::Error::other(format!("Duplicate mapping for {name}")));
            }
            if value.as_bool() == Some(false) {
                self.mappings.remove(&name);
            } else if let Some(target) = value.as_str() {
                self.mappings.insert(name, program(target)?);
            } else {
                return Err(io::Error::other(format!(
                    "Expected a program name or false for {name}"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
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

#[cfg(unix)]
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
    fn startup_scripts_follow_config_order_and_can_be_disabled() -> io::Result<()> {
        let base = env::current_dir()?;
        let system = base.join("system/batchnix.toml");
        let user = base.join("user/batchnix.toml");
        let mut config = Config::default();
        config.merge(&system, include_str!("../../batchnix.toml"))?;
        assert!(config.startup.is_empty());
        let text = "[interactive]\nstartup = 'init script.cmd'";
        config.merge(&system, text)?;
        config.merge(&user, text)?;
        assert_eq!(
            config.startup,
            [
                base.join("system/init script.cmd"),
                base.join("user/init script.cmd")
            ]
        );
        config.merge(&user, "[interactive]\nstartup = false")?;
        assert!(config.startup.is_empty());
        Ok(())
    }

    #[test]
    fn reject_invalid_interactive_settings() -> io::Result<()> {
        let path = env::current_dir()?.join("batchnix.toml");
        for setting in [
            "startup = true",
            "startup = ' '",
            "startup = []",
            "unknown = false",
        ] {
            assert!(
                Config::default()
                    .merge(&path, &format!("[interactive]\n{setting}"))
                    .is_err()
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn user_entries_override_or_remove_package_defaults() -> io::Result<()> {
        let mut config = Config::default();
        let path = Path::new("/etc/batchnix.toml");
        config.merge(path, include_str!("../../batchnix.toml"))?;
        assert_eq!(config.mappings["curl.exe"], "curl");
        assert_eq!(config.mappings["tar.exe"], "bsdtar");
        assert_eq!(config.mappings["git.exe"], "git");
        config.merge(
            path,
            r#"[executables]
            "CURL.EXE" = "/opt/my tools/curl"
            "tar.exe" = false
        "#,
        )?;
        assert_eq!(config.mappings["curl.exe"], "/opt/my tools/curl");
        assert!(!config.mappings.contains_key("tar.exe"));
        assert_eq!(config.mappings["git.exe"], "git");
        Ok(())
    }
}
