//! Read and write the transferable portion of ROBOCOPY job files.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::options::Request;
#[cfg(windows)]
use crate::platform::code_page;
use crate::shell::Shell;

pub(super) fn expand(
    shell: &Shell,
    arguments: Vec<String>,
) -> io::Result<(Vec<Vec<String>>, Vec<PathBuf>)> {
    let mut command_line = Vec::new();
    let mut layers = Vec::new();
    let mut jobs = Vec::new();
    for argument in arguments {
        let Some((name, value)) = argument.split_once(':') else {
            command_line.push(argument);
            continue;
        };
        if !name.eq_ignore_ascii_case("/JOB") {
            command_line.push(argument);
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
        } else if let Some(bytes) = content.strip_prefix(&[0xef, 0xbb, 0xbf]) {
            String::from_utf8(bytes.to_vec())
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        } else if content.starts_with(b":: Robocopy Job\r\n") {
            // Older Batchnix releases used UTF-8 for jobs with this header.
            match String::from_utf8(content) {
                Ok(text) => text,
                Err(error) => decode_legacy(shell, &error.into_bytes())?,
            }
        } else {
            decode_legacy(shell, &content)?
        };

        let mut layer = Vec::new();
        for line in content.lines() {
            let line = line.trim();
            if line.starts_with("::") {
                continue;
            }
            let line = line
                .split_once("\t::")
                .map_or(line, |(text, _)| text.trim());
            let line = line
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .unwrap_or(line);
            if !line.is_empty() {
                layer.push(line.to_owned());
            }
        }
        layers.push(layer);
    }
    layers.push(command_line);
    Ok((layers, jobs))
}

pub(super) fn save(
    shell: &Shell,
    request: &Request,
    name: &str,
    source: Option<&Path>,
    destination: Option<&Path>,
) -> io::Result<()> {
    let path = resolve(shell, name)?;
    let mut output = crate::platform::transfer::StagedFile::new(&path)?;
    let mut line = |line: &str| -> io::Result<()> {
        output
            .as_file_mut()
            .write_all(&encode_legacy(shell, line)?)?;
        output.as_file_mut().write_all(b"\r\n")
    };
    line(":: Robocopy Job (Batchnix)")?;
    if let Some(source) = source {
        line(&format!("\t/SD:{}", source.display()))?;
    } else {
        line("\t/NOSD")?;
    }
    if let Some(destination) = destination {
        line(&format!("\t/DD:{}", destination.display()))?;
    } else {
        line("\t/NODD")?;
    }
    line("\t/IF")?;
    for mask in &request.masks {
        line(&format!("\t\t{}", mask.text()))?;
    }
    for (name, masks) in [
        ("/XD", &request.exclude_dirs),
        ("/XF", &request.exclude_files),
    ] {
        line(&format!("\t{name}"))?;
        for mask in masks {
            line(&format!("\t\t{}", mask.text()))?;
        }
    }
    for option in &request.job_options {
        line(&format!("\t{option}"))?;
    }
    output.install()?;
    Ok(())
}

fn legacy_page(shell: &Shell) -> u16 {
    #[cfg(windows)]
    {
        let _ = shell;
        code_page::legacy_console_code_page() as u16
    }
    #[cfg(unix)]
    match shell.active_page() {
        65001 => 1252,
        page => page,
    }
}

fn decode_legacy(shell: &Shell, bytes: &[u8]) -> io::Result<String> {
    #[cfg(windows)]
    return code_page::decode(bytes, legacy_page(shell).into());
    #[cfg(unix)]
    Ok(crate::io::encoding::decode(legacy_page(shell), bytes).into_owned())
}

fn encode_legacy(shell: &Shell, text: &str) -> io::Result<Vec<u8>> {
    #[cfg(windows)]
    return code_page::encode(text, legacy_page(shell).into());
    #[cfg(unix)]
    {
        let page = legacy_page(shell);
        let bytes = crate::io::encoding::encode(page, text);
        if crate::io::encoding::decode(page, &bytes) != text {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Character cannot be written to a code page {page} job file"),
            ));
        }
        Ok(bytes)
    }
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
