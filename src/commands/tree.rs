//! TREE directory traversal and tree rendering.

use std::io::{self};
use std::path::Path;

use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};

pub(super) fn run(
    shell: &mut Shell,
    arguments: Vec<String>,
    streams: &mut Streams,
) -> ExecutionResult {
    let mut ascii = false;
    let mut files = false;
    let mut root = None;
    for arg in arguments {
        match arg.to_ascii_uppercase().as_str() {
            "/A" => ascii = true,
            "/F" => files = true,
            _ if super::compact::group(&arg, |p| matches!(p, "A" | "F")) => {
                streams.write_stdout_line(&format!("Parameter format not correct - {arg}"))?;
                return shell.complete_with_status(0);
            }
            _ if root.is_none() => root = Some(shell.paths.resolve_path(&arg)?),
            _ => return Err(io::Error::other("TREE takes one directory")),
        }
    }
    let root = root.unwrap_or_else(|| shell.paths.host_working_dir());
    streams.write_stdout_line(&shell.paths.display_path(&root))?;
    print_tree(&root, "", ascii, files, streams)?;
    shell.complete_with_status(0)
}

fn print_tree(
    root: &Path,
    prefix: &str,
    ascii: bool,
    files: bool,
    streams: &mut Streams,
) -> io::Result<()> {
    let (branch, end, vertical) = if ascii {
        ("+---", "\\---", "|   ")
    } else {
        ("├───", "└───", "│   ")
    };
    let mut entries = root.read_dir()?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_cached_key(|entry| entry.file_name().to_string_lossy().to_lowercase());
    let mut directories = Vec::new();
    let mut wrote_files = false;
    for entry in entries {
        if entry.file_type()?.is_dir() {
            directories.push(entry);
        } else if files {
            wrote_files = true;
            streams.write_stdout_line(&format!(
                "{prefix}    {}",
                entry.file_name().to_string_lossy()
            ))?;
        }
    }
    if wrote_files {
        streams.write_stdout_line(&format!("{prefix}    "))?;
    }
    for (index, entry) in directories.iter().enumerate() {
        let last = index + 1 == directories.len();
        let marker = if last { end } else { branch };
        streams.write_stdout_line(&format!(
            "{prefix}{marker}{}",
            entry.file_name().to_string_lossy()
        ))?;
        let child = format!("{prefix}{}", if last { "    " } else { vertical });
        print_tree(&entry.path(), &child, ascii, files, streams)?;
    }
    Ok(())
}
