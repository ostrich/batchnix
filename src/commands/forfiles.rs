//! FORFILES selection and one child command per selected entry.

use std::{fs, io, ops::Range, path::PathBuf};

use super::options::require_operand;
use crate::calendar::{self, Date, FileTime};
use crate::filesystem::{self, WildcardMode};
use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};

pub(super) fn run(
    shell: &mut Shell,
    arguments: Vec<String>,
    streams: &mut Streams,
) -> ExecutionResult {
    let request = match parse(shell, arguments) {
        Ok(request) => request,
        Err(error) => {
            for line in error.to_string().split('\n') {
                streams.write_stderr_line(line)?;
            }
            return shell.complete_with_status(1);
        }
    };
    if !request.root.is_dir() {
        streams.write_stderr_line("ERROR: The specified directory does not exist.")?;
        return shell.complete_with_status(1);
    }
    let entries = candidates(&request)?;
    let fields = placeholders(&request.command);
    let selected = select(entries, request.date_filter, &fields)?;
    if selected.is_empty() {
        if request.date_filter.is_some() {
            streams
                .write_stderr_line("ERROR: No files found with the specified search criteria.")?;
        } else {
            streams.write_stderr_line(&format!(
                r#"ERROR: Files of type "{}" not found. "#,
                request.mask
            ))?;
        }
        return shell.complete_with_status(1);
    }
    streams.write_stdout_line("")?;
    execute(shell, streams, &request, &fields, selected)?;
    shell.complete_with_status(0)
}

struct Request {
    root: PathBuf,
    mask: String,
    recursive: bool,
    date_filter: Option<DateFilter>,
    command: String,
}

fn parse(shell: &Shell, arguments: Vec<String>) -> io::Result<Request> {
    let mut root = shell.paths.host_working_dir();
    let mut mask = "*".to_owned();
    let mut recursive = false;
    let mut date_filter = None;
    let mut command = "cmd /c echo @file".to_owned();
    let mut args = arguments.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_ascii_uppercase().as_str() {
            "/P" => {
                root = shell
                    .paths
                    .resolve_path(&require_operand(&mut args, &arg)?)?
            }
            "/M" => mask = require_operand(&mut args, &arg)?,
            "/S" => recursive = true,
            "/D" => date_filter = Some(parse_date_filter(&require_operand(&mut args, &arg)?)?),
            "/C" => {
                let operand = require_operand(&mut args, &arg)?;
                if operand.is_empty() {
                    return Err(io::Error::other(
                        "ERROR: Value for '/C' option cannot be empty.\nType \"FORFILES /?\" for usage.",
                    ));
                }
                command = decode_hex(&operand)?;
            }
            _ => {
                return Err(io::Error::other(format!(
                    "ERROR: Invalid argument/option - '{arg}'.\nType \"FORFILES /?\" for usage."
                )));
            }
        }
    }
    Ok(Request {
        root,
        mask,
        recursive,
        date_filter,
        command,
    })
}

#[derive(Clone, Copy)]
enum DateFilter {
    After(FileTime),
    Through(FileTime),
}

impl DateFilter {
    fn matches(self, modified: FileTime) -> bool {
        match self {
            Self::After(cutoff) => modified > cutoff,
            Self::Through(cutoff) => modified <= cutoff,
        }
    }
}

fn parse_date_filter(input: &str) -> io::Result<DateFilter> {
    let (after, operand) = if let Some(text) = input.strip_prefix('-') {
        (false, text)
    } else {
        (true, input.strip_prefix('+').unwrap_or(input))
    };
    let invalid =
        || io::Error::other("ERROR: Invalid date specified.\nType \"FORFILES /?\" for usage.");
    let date = if operand.contains('/') {
        Date::strptime("%m/%d/%Y", operand).map_err(|_| invalid())?
    } else {
        let days = operand
            .parse::<u64>()
            .ok()
            .filter(|days| *days <= 32_768)
            .ok_or_else(invalid)?;
        let days = days as i64;
        calendar::days_from_today(if after { days } else { -days }).ok_or_else(invalid)?
    };
    // Stock /D uses 23:59:58 as the cutoff on either side of the date.
    // Compare local wall times so the cutoff also holds on 23- and 25-hour days.
    let day = if after {
        date.yesterday().map_err(|_| invalid())?
    } else {
        date
    };
    let cutoff = day.at(23, 59, 58, 0).into();
    Ok(if after {
        DateFilter::After(cutoff)
    } else {
        DateFilter::Through(cutoff)
    })
}

fn decode_hex(text: &str) -> io::Result<String> {
    let mut output = String::new();
    let mut rest = text;
    while let Some(index) = rest.find("0x") {
        output.push_str(&rest[..index]);
        rest = &rest[index + 2..];
        if let Some((hex, byte)) = rest
            .get(..2)
            .and_then(|hex| u8::from_str_radix(hex, 16).ok().map(|byte| (hex, byte)))
        {
            if byte == 0 || !byte.is_ascii() {
                return Err(io::Error::other("FORFILES requires ASCII 0xHH escapes"));
            }
            output.push(char::from(byte));
            rest = &rest[hex.len()..];
        } else {
            output.push_str("0x");
        }
    }
    output.push_str(rest);
    Ok(output)
}

#[derive(Clone, Copy)]
enum Field {
    File,
    Name,
    Extension,
    Path,
    RelativePath,
    IsDirectory,
    Size,
    Date,
    Time,
}

impl Field {
    const NAMES: [(&str, Self); 9] = [
        ("file", Self::File),
        ("fname", Self::Name),
        ("ext", Self::Extension),
        ("path", Self::Path),
        ("relpath", Self::RelativePath),
        ("isdir", Self::IsDirectory),
        ("fsize", Self::Size),
        ("fdate", Self::Date),
        ("ftime", Self::Time),
    ];
}

type Placeholder = (Range<usize>, Field);
type Selected = (PathBuf, fs::Metadata, Option<FileTime>);

fn candidates(request: &Request) -> io::Result<Vec<PathBuf>> {
    let mut entries = Vec::new();
    // FORFILES requires a dot for `*.*`. DIR also matches names
    // without an extension, so we need different wildcard rules.
    let mask = filesystem::Wildcard::new(&request.mask, WildcardMode::RequiredDot);
    if request.recursive {
        filesystem::walk(&request.root, &mut |_, listing| {
            entries.extend(listing.matches(&mask)?);
            Ok(())
        })?;
    } else {
        entries = filesystem::Directory::new(&request.root).matches(&mask)?;
    }
    Ok(entries)
}

fn placeholders(command: &str) -> Vec<Placeholder> {
    command
        .match_indices('@')
        .filter_map(|(start, _)| {
            let tail = &command[start + 1..];
            Field::NAMES.iter().find_map(|&(name, field)| {
                tail.as_bytes()
                    .get(..name.len())
                    .filter(|prefix| prefix.eq_ignore_ascii_case(name.as_bytes()))
                    .map(|_| (start..start + 1 + name.len(), field))
            })
        })
        .collect()
}

fn select(
    entries: Vec<PathBuf>,
    date_filter: Option<DateFilter>,
    placeholders: &[Placeholder],
) -> io::Result<Vec<Selected>> {
    let needs_time = date_filter.is_some()
        || placeholders
            .iter()
            .any(|(_, name)| matches!(name, Field::Date | Field::Time));
    let mut selected = Vec::new();
    for path in entries {
        let metadata = path.metadata()?;
        let modified = if needs_time {
            Some(calendar::local(metadata.modified()?)?)
        } else {
            None
        };
        if date_filter.is_none_or(|filter| filter.matches(modified.unwrap())) {
            selected.push((path, metadata, modified));
        }
    }
    Ok(selected)
}

fn execute(
    shell: &Shell,
    streams: &mut Streams,
    request: &Request,
    placeholders: &[Placeholder],
    selected: Vec<Selected>,
) -> io::Result<()> {
    let command = &request.command;
    let mut output = String::new();
    for (path, metadata, modified) in selected {
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        let (stem, extension) = filename.rsplit_once('.').unwrap_or((&filename, ""));
        let quote = |text: &str| format!("\"{text}\"");
        let mut offset = 0;
        output.clear();
        // Expand placeholders once. If a filename contains `@PATH`,
        // leave those characters alone when inserting the name.
        for (range, placeholder) in placeholders {
            output.push_str(&command[offset..range.start]);
            let replacement = match placeholder {
                Field::File => quote(&filename),
                Field::Name => quote(stem),
                Field::Extension => quote(extension),
                Field::Path => quote(&shell.paths.display_path(&path)),
                Field::RelativePath => quote(&format!(
                    ".\\{}",
                    path.strip_prefix(&request.root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('/', "\\")
                )),
                Field::IsDirectory => if metadata.is_dir() { "TRUE" } else { "FALSE" }.to_owned(),
                Field::Size => if metadata.is_dir() { 0 } else { metadata.len() }.to_string(),
                Field::Date => modified.unwrap().date.short(),
                Field::Time => modified.unwrap().clock(),
            };
            output.push_str(&replacement);
            offset = range.end;
        }
        output.push_str(&command[offset..]);
        let mut child = shell.child_inheriting_batch_context();
        child.execute_source(&output, streams)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opposite_filters_split_at_the_last_two_seconds() {
        let since = parse_date_filter("+3/1/2024").unwrap();
        let through = parse_date_filter("-2/29/2024").unwrap();
        let leap_day = Date::new(2024, 2, 29).unwrap();
        let cutoff = leap_day.at(23, 59, 58, 0).into();
        let later = leap_day.at(23, 59, 58, 100).into();
        assert!(!since.matches(cutoff));
        assert!(through.matches(cutoff));
        assert!(since.matches(later));
        assert!(!through.matches(later));
        assert!(parse_date_filter("2/29/2023").is_err());
    }
}
