//! ATTRIB option parsing, recursive selection, and DOS attribute display.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::{
    filesystem::{Directory, Wildcard, WildcardMode, has_wildcards, parent_pattern},
    io::Streams,
    platform::metadata::{
        self, ARCHIVE, ENCRYPTED, HIDDEN, INTEGRITY, NO_SCRUB, NOT_INDEXED, OFFLINE, PINNED,
        READONLY, SYSTEM, UNPINNED, dos_attributes,
    },
    shell::{ExecutionResult, Shell},
};

const EDITABLE: [(char, u32); 9] = [
    ('A', ARCHIVE),
    ('S', SYSTEM),
    ('H', HIDDEN),
    ('R', READONLY),
    ('O', OFFLINE),
    ('I', NOT_INDEXED),
    ('X', NO_SCRUB),
    ('P', PINNED),
    ('U', UNPINNED),
];

pub(super) fn run(
    shell: &mut Shell,
    arguments: Vec<String>,
    streams: &mut Streams,
) -> ExecutionResult {
    match Request::parse(arguments) {
        Ok(request) => request.run(shell, streams)?,
        Err(error) => streams.write_stdout_line(&error)?,
    }
    shell.complete_with_status(0)
}

#[derive(Default)]
struct Request {
    operand: String,
    recurse: bool,
    directories: bool,
    link: bool,
    set: u32,
    clear: u32,
}

impl Request {
    fn parse(arguments: Vec<String>) -> Result<Self, String> {
        let mut request = Self::default();
        let mut invalid = None;
        for arg in arguments {
            let upper = arg.to_ascii_uppercase();
            match upper.as_str() {
                "/S" if !request.recurse => request.recurse = true,
                "/D" if !request.directories => request.directories = true,
                "/L" if !request.link => request.link = true,
                switch if switch.starts_with(['+', '-']) => {
                    let flag = EDITABLE
                        .iter()
                        .find(|(letter, _)| switch.len() == 2 && switch.ends_with(*letter))
                        .map(|&(_, flag)| flag)
                        .ok_or_else(|| format!("Invalid switch - {arg}"))?;
                    let flags = if switch.starts_with('+') {
                        &mut request.set
                    } else {
                        &mut request.clear
                    };
                    if *flags & flag != 0 {
                        return Err(format!("Invalid switch - {arg}"));
                    }
                    *flags |= flag;
                }
                _ if super::options::is_switch(&arg) => {
                    if invalid.replace(arg).is_some() {
                        return Err("Parameter format not correct -".into());
                    }
                }
                _ if request.operand.is_empty() => request.operand = arg,
                _ => return Err("Parameter format not correct -".into()),
            }
        }
        if let Some(arg) = invalid {
            return Err(format!("Invalid switch - {arg}"));
        }
        if request.set & request.clear != 0 {
            return Err("Parameter format not correct -".into());
        }
        if request.operand.is_empty() {
            request.operand = "*.*".into();
        }
        Ok(request)
    }

    fn run(&self, shell: &Shell, streams: &mut Streams) -> io::Result<()> {
        let (parent, mask) = parent_pattern(&self.operand);
        let directory = match shell.paths.resolve_path(parent) {
            Ok(path) if path.is_dir() => path,
            Ok(path) => {
                let directory: PathBuf = path.components().collect();
                return streams.write_stdout_line(&format!(
                    "Path not found - {}",
                    shell.paths.display_path(&directory),
                ));
            }
            Err(_) => return streams.write_stdout_line(&format!("Path not found - {parent}")),
        };
        let mut listing = Listing {
            request: self,
            mask: Wildcard::new(mask, WildcardMode::Dos),
            allow_directory: self.directories || (!self.recurse && !has_wildcards(mask)),
            shell,
            streams,
        };
        if matches!(mask, "." | "..") && !self.recurse {
            // Resolve .. before translating a drive root into its host directory.
            let logical = shell.paths.resolve_path(&self.operand)?;
            let path = logical.canonicalize()?;
            let shown = if logical.ends_with("..") {
                directory.parent().unwrap_or(&directory)
            } else {
                &logical
            };
            return listing.apply(&path, &path.metadata()?, &shell.paths.display_path(shown));
        }
        if mask.is_empty() || !listing.visit(&directory, &mut Vec::new())? {
            listing
                .streams
                .write_stdout_line(&format!("File not found - {}", self.operand))?;
        }
        Ok(())
    }

    fn desired(&self, current: u32) -> u32 {
        // Pinned and unpinned are opposing states.
        let opposite = match self.set & (PINNED | UNPINNED) {
            PINNED => UNPINNED,
            UNPINNED => PINNED,
            _ => 0,
        };
        (current | self.set) & !(self.clear | opposite)
    }
}

struct Listing<'a> {
    request: &'a Request,
    mask: Wildcard,
    allow_directory: bool,
    shell: &'a Shell,
    streams: &'a mut Streams,
}

impl Listing<'_> {
    fn visit(&mut self, directory: &Path, ancestors: &mut Vec<PathBuf>) -> io::Result<bool> {
        let entries = Directory::new(directory);
        let mut found = false;
        if self.request.recurse {
            let identity = match directory.canonicalize() {
                Ok(identity) => identity,
                Err(error) => return self.directory_error(directory, error),
            };
            // Check for loops only among this directory's ancestors. That stops
            // a junction leading back to a parent while allowing two different
            // paths to list the same directory.
            if ancestors.contains(&identity) {
                return Ok(false);
            }
            let children = match entries.matches(&Wildcard::new("*.*", WildcardMode::Dos)) {
                Ok(children) => children,
                Err(error) => return self.directory_error(directory, error),
            };
            ancestors.push(identity);
            // Stock ATTRIB /S /L still visits junction descendants. See
            // attrib-torture.junction-recursion-link-mode.
            for path in children.into_iter().filter(|path| path.is_dir()) {
                found |= self.visit(&path, ancestors)?;
            }
            ancestors.pop();
        }
        let matches = match entries.matches(&self.mask) {
            Ok(matches) => matches,
            Err(error) => return self.directory_error(directory, error),
        };
        for path in matches {
            let Ok(entry) = path.symlink_metadata() else {
                continue;
            };
            let is_link = metadata::is_link(&entry);
            let is_directory = metadata::is_directory_entry(&entry) || (is_link && path.is_dir());
            if is_directory && !self.allow_directory {
                continue;
            }
            found = true;
            // Show the path the user supplied even when we change the target
            // of a link. With /L, change the link itself.
            let display = self.shell.paths.display_path(&path);
            if is_link && !self.request.link {
                match path
                    .canonicalize()
                    .and_then(|target| target.metadata().map(|entry| (target, entry)))
                {
                    Ok((target, entry)) => self.apply(&target, &entry, &display)?,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        self.streams.write_stdout_line(&format!(
                            "The target of the symbolic link {display} does not exist"
                        ))?
                    }
                    Err(_) => self
                        .streams
                        .write_stdout_line(&format!("Access denied - {display}"))?,
                }
            } else {
                self.apply(&path, &entry, &display)?;
            }
        }
        Ok(found)
    }

    fn directory_error(&mut self, directory: &Path, error: io::Error) -> io::Result<bool> {
        match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Ok(false),
            io::ErrorKind::PermissionDenied => {
                // We already reported why this directory couldn't be read. Continue
                // with the others without also printing “file not found”.
                let shown = self.shell.paths.display_path(directory);
                self.streams
                    .write_stdout_line(&format!("Access denied - {shown}"))?;
                Ok(true)
            }
            _ => Err(error),
        }
    }

    fn apply(&mut self, path: &Path, entry: &fs::Metadata, display: &str) -> io::Result<()> {
        let current = dos_attributes(path, entry);
        if self.request.set | self.request.clear == 0 {
            return self
                .streams
                .write_stdout_line(&format!("{}{display}", columns(current)));
        }
        for (flag, name) in [(HIDDEN, "hidden"), (SYSTEM, "system")] {
            if current & flag != 0 && (self.request.set | self.request.clear) & flag == 0 {
                return self
                    .streams
                    .write_stdout_line(&format!("Not resetting {name} file - {display}"));
            }
        }
        let desired = self.request.desired(current);
        if let Err(error) = metadata::update_dos_attributes(
            path,
            entry,
            current,
            desired,
            self.request.set | self.request.clear,
        ) {
            let message = match error.kind() {
                io::ErrorKind::PermissionDenied => "Access denied".to_owned(),
                io::ErrorKind::NotFound => "File not found".to_owned(),
                _ => error.to_string(),
            };
            self.streams
                .write_stdout_line(&format!("{message} - {display}"))?;
        }
        Ok(())
    }
}

fn columns(attributes: u32) -> String {
    [
        (ARCHIVE, 'A'),
        (0, ' '),
        (0, ' '),
        (SYSTEM, 'S'),
        (HIDDEN, 'H'),
        (READONLY, 'R'),
        (0, ' '),
        (OFFLINE, 'O'),
        (NOT_INDEXED, 'I'),
        (ENCRYPTED, 'E'),
        (0, ' '),
        (NO_SCRUB, 'X'),
        (INTEGRITY, 'V'),
        (PINNED, 'P'),
        (UNPINNED, 'U'),
    ]
    .into_iter()
    .map(|(flag, letter)| if attributes & flag != 0 { letter } else { ' ' })
    .chain([' '; 6])
    .collect()
}
