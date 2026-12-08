//! Read and write the transferable portion of ROBOCOPY job files.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::options::Request;
use crate::shell::Shell;

pub(super) fn expand(
    shell: &Shell,
    arguments: Vec<String>,
) -> io::Result<(Vec<String>, Vec<PathBuf>)> {
    let mut result = Vec::new();
    let mut jobs = Vec::new();
    for argument in arguments {
        let Some((name, value)) = argument.split_once(':') else {
            result.push(argument);
            continue;
        };
        if !name.eq_ignore_ascii_case("/JOB") {
            result.push(argument);
            continue;
        }
        let path = resolve(shell, value)?;
        let content = fs::read(&path)?;
        jobs.push(path);
        let content = if let Some(bytes) = content.strip_prefix(&[0xff, 0xfe]) {
            if bytes.len() % 2 != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Incomplete UTF-16 job file",
                ));
            }
            let words: Vec<_> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect();
            String::from_utf16(&words)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        } else {
            String::from_utf8(content)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        };

        for line in content.lines() {
            let line = line.trim();
            if line.starts_with("::") {
                continue;
            }
            let line = line
                .split_once("\t::")
                .map_or(line, |(text, _)| text.trim());
            if !line.is_empty() {
                result.push(line.to_owned());
            }
        }
    }
    Ok((result, jobs))
}

pub(super) fn save(
    shell: &Shell,
    request: &Request,
    name: &str,
    source: Option<&Path>,
    destination: Option<&Path>,
) -> io::Result<()> {
    let path = resolve(shell, name)?;
    let mut output = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    let mut line = |line: &str| -> io::Result<()> {
        output.write_all(line.as_bytes())?;
        output.write_all(b"\r\n")
    };
    line(":: Robocopy Job")?;
    if let Some(source) = source {
        line(&format!("\t/SD:{}", source.display()))?;
    }
    if let Some(destination) = destination {
        line(&format!("\t/DD:{}", destination.display()))?;
    }
    line("\t/IF")?;
    for mask in &request.masks {
        line(&format!("\t\t{}", mask.text))?;
    }
    for (name, masks) in [
        ("/XD", &request.exclude_dirs),
        ("/XF", &request.exclude_files),
    ] {
        line(&format!("\t{name}"))?;
        for mask in masks {
            line(&format!("\t\t{}", mask.text))?;
        }
    }
    for option in &request.job_options {
        line(&format!("\t{option}"))?;
    }
    output.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn resolve(shell: &Shell, name: &str) -> io::Result<PathBuf> {
    if name.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Missing job file name",
        ));
    }
    let mut path = shell.paths.resolve_path(name)?;
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rcj"))
    {
        let mut filename = path
            .file_name()
            .ok_or_else(|| io::Error::other("Invalid job path"))?
            .to_owned();
        filename.push(".rcj");
        path.set_file_name(filename);
    }
    Ok(path)
}
