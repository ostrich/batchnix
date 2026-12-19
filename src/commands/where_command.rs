//! WHERE lookup through filesystem patterns and shell search paths.

use std::{collections::HashSet, io, path::PathBuf};

use super::options::{ParseError, is_switch_unless_existing_path, require_operand};
use crate::filesystem::{self, Directory, Wildcard, WildcardMode};
use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};

pub(super) fn run(
    shell: &mut Shell,
    arguments: Vec<String>,
    streams: &mut Streams,
) -> ExecutionResult {
    let request = match parse(shell, arguments) {
        Ok(request) => request,
        Err(ParseError::Io(error)) => return Err(error),
        Err(ParseError::Usage(message)) => {
            for line in message.split('\n') {
                streams.write_stderr_line(line)?;
            }
            return shell.complete_with_status(2);
        }
    };
    let (found, missing) = find_paths(shell, &request)?;
    report(shell, streams, &request, &found, &missing)?;
    shell.complete_with_status(i32::from(found.is_empty()))
}

struct Request {
    quiet: bool,
    quote_paths: bool,
    show_metadata: bool,
    recursive_root: Option<PathBuf>,
    operands: Vec<String>,
}

fn parse(shell: &Shell, arguments: Vec<String>) -> Result<Request, ParseError> {
    let mut quiet = false;
    let mut quote_paths = false;
    let mut show_metadata = false;
    let mut recursive_root = None;
    let mut operands = Vec::new();
    let mut args = arguments.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_ascii_uppercase().as_str() {
            "/Q" => quiet = true,
            "/F" => quote_paths = true,
            "/T" => show_metadata = true,
            "/R" => {
                recursive_root = Some(
                    shell
                        .paths
                        .resolve_path(&require_operand(&mut args, "/R")?)?,
                )
            }
            _ if is_switch_unless_existing_path(&arg) => {
                return Err(ParseError::Usage(format!(
                    "ERROR: Invalid argument or option - '{arg}'.\nType \"WHERE /?\" for usage help."
                )));
            }
            _ => operands.push(arg),
        }
    }
    if operands.is_empty() {
        return Err(ParseError::Usage("WHERE requires a pattern".into()));
    }
    Ok(Request {
        quiet,
        quote_paths,
        show_metadata,
        recursive_root,
        operands,
    })
}

struct Search<'a> {
    operand: &'a str,
    paths: Vec<PathBuf>,
    masks: Vec<Wildcard>,
    matched: bool,
}

impl<'a> Search<'a> {
    fn new(shell: &Shell, operand: &'a str, recursive: bool) -> io::Result<Self> {
        let (paths, pattern) = if recursive {
            (Vec::new(), operand)
        } else if let Some(selector) = operand.strip_prefix('$') {
            let (name, mask) = selector
                .split_once(':')
                .ok_or_else(|| io::Error::other("Invalid WHERE environment selector"))?;
            let paths = shell.lookup_variable(name).unwrap_or_default();
            (lookup_directories(shell, &paths)?, mask)
        } else if let Some((prefix, mask)) = operand.rsplit_once(':') {
            (lookup_directories(shell, prefix)?, mask)
        } else if operand.contains(['/', '\\']) {
            (Vec::new(), operand)
        } else {
            let mut paths = vec![shell.paths.host_working_dir().to_owned()];
            if let Some(value) = shell.env.get("PATH") {
                if cfg!(windows) || value.contains(';') {
                    paths.extend(lookup_directories(shell, value)?);
                } else {
                    paths.extend(shell.program_search_dirs());
                }
            }
            (paths, operand)
        };
        let mut masks = vec![Wildcard::new(pattern, WildcardMode::RequiredQuestion)];
        if !pattern.contains('.')
            && let Some(extensions) = shell.env.get("PATHEXT")
        {
            masks.extend(
                extensions
                    .split(';')
                    .filter(|suffix| !suffix.is_empty())
                    .map(|suffix| {
                        Wildcard::new(
                            &format!("{pattern}{suffix}"),
                            WildcardMode::RequiredQuestion,
                        )
                    }),
            );
        }
        Ok(Self {
            operand,
            paths,
            masks,
            matched: false,
        })
    }

    fn append_matches(&mut self, listing: &Directory, found: &mut Vec<PathBuf>) -> io::Result<()> {
        for path in listing
            .matches_any(&self.masks)?
            .into_iter()
            .filter(|path| path.is_file())
        {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            // A single scan serves all masks, but each matching mask contributes an
            // output row. Counting here preserves duplicates from overlapping masks.
            let count = self.masks.iter().filter(|mask| mask.matches(&name)).count();
            self.matched = true;
            found.extend(std::iter::repeat_n(&path, count).cloned());
        }
        Ok(())
    }
}

fn lookup_directories(shell: &Shell, paths: &str) -> io::Result<Vec<PathBuf>> {
    paths
        .split(';')
        // WHERE treats quotes inside a search-list value as literal.
        .filter(|path| !path.is_empty() && !path.contains('"'))
        .map(|path| shell.paths.resolve_path(path))
        .collect()
}

fn find_paths<'a>(shell: &Shell, request: &'a Request) -> io::Result<(Vec<PathBuf>, Vec<&'a str>)> {
    let mut operands = HashSet::new();
    let mut searches = request
        .operands
        .iter()
        .filter(|operand| operands.insert(operand.to_lowercase()))
        .map(|operand| Search::new(shell, operand, request.recursive_root.is_some()))
        .collect::<io::Result<Vec<_>>>()?;
    let mut found = Vec::new();
    if let Some(root) = &request.recursive_root {
        filesystem::walk(root, &mut |_, listing| {
            let start = found.len();
            for search in &mut searches {
                search.append_matches(listing, &mut found)?;
            }
            found[start..].sort_by_cached_key(|path| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase()
            });
            Ok(())
        })?;
    } else {
        for search in &mut searches {
            let mut directories = HashSet::new();
            for directory in std::mem::take(&mut search.paths) {
                let directory: PathBuf = directory.components().collect();
                let identity = directory
                    .canonicalize()
                    .unwrap_or_else(|_| directory.clone());
                if directories.insert(identity) {
                    search.append_matches(&Directory::new(&directory), &mut found)?;
                }
            }
            // Explicit selectors, paths and wildcards cannot be mapping keys.
            if !search.matched
                && let Some(path) = shell.mapped_program(search.operand)
            {
                found.push(path);
                search.matched = true;
            }
        }
    }
    let missing = searches
        .into_iter()
        .filter(|search| !search.matched)
        .map(|search| search.operand)
        .collect();
    Ok((found, missing))
}

fn report(
    shell: &Shell,
    streams: &mut Streams,
    request: &Request,
    found: &[PathBuf],
    missing: &[&str],
) -> io::Result<()> {
    if !request.quiet {
        for path in found {
            let text = shell.paths.display_path(path);
            let text = if request.quote_paths {
                format!("\"{text}\"")
            } else {
                text
            };
            if request.show_metadata {
                let info = path.metadata()?;
                let modified = crate::calendar::local(info.modified()?)?;
                streams.write_stdout_line(&format!(
                    "{:>10}    {}   {}  {text}",
                    info.len(),
                    modified.date.short(),
                    modified.clock()
                ))?;
            } else {
                streams.write_stdout_line(&text)?;
            }
        }
        if found.is_empty() {
            streams.write_stderr_line("INFO: Could not find files for the given pattern(s).")?;
        } else {
            for pattern in missing {
                streams.write_stderr_line(&format!("INFO: Could not find \"{pattern}\"."))?;
            }
        }
    }
    Ok(())
}
