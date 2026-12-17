//! FIND literal search with line numbering and per-file counts.

use std::{
    fs::File,
    io::{self, Read, Write},
};

use memchr::memmem::Finder;

use super::options::is_switch_unless_existing_path;
use crate::filesystem::{self, WildcardMode, is_offline};
use crate::io::{Streams, records};
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::ArgumentTail;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: ArgumentTail<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    match search(shell, argument_tail, streams) {
        Ok(code) => shell.complete_with_status(code),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Err(error),
        Err(error) => {
            streams.write_stderr_line(&error.to_string())?;
            shell.complete_with_status(2)
        }
    }
}

#[derive(Default)]
struct Request {
    ignore_case: bool,
    invert_match: bool,
    number_lines: bool,
    count_only: bool,
    include_offline: bool,
    pattern: Option<String>,
    files: Vec<(String, String)>,
}

impl Request {
    fn parse(argument_tail: ArgumentTail<'_>) -> io::Result<Self> {
        let mut request = Self::default();
        for raw in argument_tail.words() {
            let arg = raw.decode();
            match arg.to_ascii_uppercase().as_str() {
                "/I" => request.ignore_case = true,
                "/V" => request.invert_match = true,
                "/N" => request.number_lines = true,
                "/C" => request.count_only = true,
                "/OFF" | "/OFFLINE" => request.include_offline = true,
                _ if super::compact::group(raw.source(), |p| {
                    matches!(p, "I" | "V" | "N" | "C" | "OFF" | "OFFLINE")
                }) =>
                {
                    return Err(io::Error::other("FIND: Invalid switch"));
                }
                _ if request.pattern.is_none() => request.pattern = Some(arg),
                _ if is_switch_unless_existing_path(&arg) => {
                    return Err(io::Error::other(format!(
                        "Unsupported search option: {arg}"
                    )));
                }
                _ => request.files.push((arg, raw.source().to_owned())),
            }
        }
        Ok(request)
    }
}

fn search(
    shell: &Shell,
    argument_tail: ArgumentTail<'_>,
    streams: &mut Streams,
) -> io::Result<i32> {
    let request = Request::parse(argument_tail)?;
    let pattern = request
        .pattern
        .as_deref()
        .ok_or_else(|| io::Error::other("FIND: Parameter format not correct"))?;
    let folded = request.ignore_case.then(|| pattern.to_ascii_lowercase());
    let pattern = Finder::new(folded.as_deref().unwrap_or(pattern).as_bytes());
    if request.files.is_empty() {
        let count = read_matches(streams.stdin().clone(), streams, &request, &pattern)?;
        if request.count_only {
            streams.write_stdout_line(&count.to_string())?;
        }
        return Ok(i32::from(count == 0));
    }
    let mut total = 0;
    let mut wildcard_missed = false;
    for (file, raw) in &request.files {
        let wildcard = filesystem::has_wildcards(file);
        let mask = if wildcard {
            file.trim_end_matches('.')
        } else {
            file
        };
        let mut found = false;
        for path in filesystem::expand_operand(&shell.paths, mask, WildcardMode::Dos)? {
            if !request.include_offline && is_offline(&path) {
                continue;
            }
            let name = if wildcard {
                filesystem::matched_operand_name(mask, &path)
            } else {
                file.clone()
            }
            .to_uppercase();
            found = true;
            if path.is_dir() {
                streams.write_stderr_line(&format!("Access denied - {name}"))?;
                continue;
            }
            let input = File::open(path)?;
            streams.write_stdout_line("")?;
            if !request.count_only {
                streams.write_stdout_line(&format!("---------- {name}"))?;
            }
            let count = read_matches(input, streams, &request, &pattern)?;
            total += count;
            if request.count_only {
                streams.write_stdout_line(&format!("---------- {name}: {count}"))?;
            }
        }
        if !found {
            let label = if wildcard {
                wildcard_missed = true;
                raw.clone()
            } else {
                file.to_uppercase()
            };
            streams.write_stderr_line(&format!("File not found - {label}"))?;
        }
    }
    Ok(if total != 0 {
        0
    } else if wildcard_missed {
        2
    } else {
        1
    })
}

fn read_matches(
    source: impl Read,
    streams: &mut Streams,
    request: &Request,
    pattern: &Finder<'_>,
) -> io::Result<usize> {
    let mut count = 0;
    let mut folded = Vec::new();
    records::scan(source, |line_number, line| {
        let raw = line.strip_suffix(b"\n").unwrap_or(line);
        let text = raw.strip_suffix(b"\r").unwrap_or(raw);
        let haystack = if request.ignore_case {
            folded.clear();
            folded.extend(text.iter().map(u8::to_ascii_lowercase));
            &folded
        } else {
            text
        };
        if pattern.find(haystack).is_some() != request.invert_match {
            count += 1;
            if !request.count_only {
                if request.number_lines {
                    write!(streams.stdout_mut(), "[{line_number}]")?;
                }
                streams.stdout_mut().write_all(text)?;
                streams.write_stdout_line("")?;
            }
        }
        Ok(true)
    })?;
    Ok(count)
}
