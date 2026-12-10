//! MKLINK symbolic links, hard links, and directory junctions.

use std::{
    io,
    path::{Path, PathBuf},
};

use crate::{
    filesystem::{ShellPaths, has_wildcards},
    io::Streams,
    platform::links,
    shell::{ExecutionResult, Shell},
    syntax::decode_argument_words,
};

const USAGE: &str = include_str!("help/mklink.txt");

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let request = match Request::parse(argument_tail) {
        Ok(request) => request,
        Err(Some(error)) => {
            streams.write_stderr_line(&error)?;
            return shell.complete_with_status(1);
        }
        Err(None) => {
            streams.write_stderr_line("The syntax of the command is incorrect.")?;
            for line in USAGE.lines() {
                streams.write_stderr_line(line)?;
            }
            return shell.complete_with_status(1);
        }
    };
    match request.create(&shell.paths) {
        Ok(()) => {
            let kind = match request.kind {
                Kind::Hard => "Hardlink",
                Kind::Junction => "Junction",
                Kind::File | Kind::Directory => "symbolic link",
            };
            streams.write_stdout_line(&format!(
                "{kind} created for {} <<===>> {}",
                request.link, request.target,
            ))?;
            shell.complete_with_status(0)
        }
        Err(error) => {
            streams.write_stderr_line(&message(error))?;
            shell.complete_with_status(1)
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    File,
    Directory,
    Hard,
    Junction,
}

struct Request {
    kind: Kind,
    link: String,
    target: String,
}

impl Request {
    fn parse(argument_tail: &str) -> Result<Self, Option<String>> {
        let mut directory = false;
        let mut hard = false;
        let mut junction = false;
        let mut operands = Vec::new();
        for arg in decode_argument_words(argument_tail) {
            match arg.to_ascii_uppercase().as_str() {
                "/D" => directory = true,
                "/H" => hard = true,
                "/J" => junction = true,
                _ if super::options::is_switch(&arg) => {
                    return Err(Some(format!("Invalid switch - \"{}\".", &arg[1..])));
                }
                _ => operands.push(arg),
            }
        }
        let [link, target]: [String; 2] = operands.try_into().map_err(|_| None)?;
        if link.is_empty() || target.is_empty() {
            return Err(None);
        }
        let kind = if hard {
            Kind::Hard
        } else if junction {
            Kind::Junction
        } else if directory {
            Kind::Directory
        } else {
            Kind::File
        };
        Ok(Self { kind, link, target })
    }

    fn create(&self, paths: &ShellPaths) -> io::Result<()> {
        if path_has_wildcards(&self.link) || path_has_wildcards(&self.target) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let link = paths.resolve_path(&self.link)?;
        if !link.parent().is_some_and(Path::is_dir) {
            return Err(io::Error::other(
                "The system cannot find the path specified.",
            ));
        }
        match self.kind {
            Kind::Hard => links::hard(&link, &paths.resolve_path(&self.target)?),
            Kind::Junction => links::junction(&link, &paths.resolve_path(&self.target)?),
            Kind::File | Kind::Directory => links::symbolic(
                &link,
                &symbolic_target(paths, &self.target)?,
                matches!(self.kind, Kind::Directory),
            ),
        }
    }
}

fn path_has_wildcards(path: &str) -> bool {
    // The question mark in a Windows verbatim path is part of its prefix.
    let path = if cfg!(windows) {
        path.strip_prefix(r"\\?\").unwrap_or(path)
    } else {
        path
    };
    has_wildcards(path)
}

fn symbolic_target(paths: &ShellPaths, target: &str) -> io::Result<PathBuf> {
    if target.starts_with(['/', '\\']) || ShellPaths::drive_prefix(target).is_some() {
        return paths.resolve_path(target);
    }
    // Keep relative symlink targets relative to the link's parent. Unix needs
    // only separator translation here, even when the target does not yet exist.
    Ok(if cfg!(unix) {
        PathBuf::from(target.replace('\\', "/"))
    } else {
        PathBuf::from(target)
    })
}

fn message(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AlreadyExists => {
            "Cannot create a file when that file already exists.".into()
        }
        io::ErrorKind::NotFound => "The system cannot find the file specified.".into(),
        io::ErrorKind::PermissionDenied => "Access is denied.".into(),
        io::ErrorKind::InvalidInput => {
            "The filename, directory name, or volume label syntax is incorrect.".into()
        }
        _ => {
            let text = error.to_string();
            text.split_once(" (os error ")
                .map_or(text.as_str(), |(message, _)| message)
                .to_owned()
        }
    }
}
