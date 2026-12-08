//! FC file opening and selection of the byte or text comparison.

mod text;

use std::{
    fs::File,
    io::{self, BufRead, BufReader},
};

use super::options::{ParseError, is_switch_unless_existing_path};
use crate::filesystem::{self, WildcardMode, is_offline};
use crate::io::Streams;
use crate::io::file::{ByteComparison, CompareError, CompareFlow, compare_bytes};
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::decode_argument_words;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    if argument_tail.trim().is_empty() {
        streams.write_stderr_line("FC: Insufficient number of file specifications")?;
        streams.write_stderr_line("")?;
        return shell.complete_with_status(-1);
    }
    let request = match parse(argument_tail) {
        Ok(request) => request,
        Err(ParseError::Io(error)) => return Err(error),
        Err(ParseError::Usage(message)) => {
            streams.write_stderr_line(&message)?;
            return shell.complete_with_status(2);
        }
    };
    let status = compare_pairs(shell, streams, &request)?;
    shell.complete_with_status(status)
}

struct Request {
    left: String,
    right: String,
    binary_mode_override: Option<bool>,
    include_offline: bool,
    text: text::Options,
}

fn parse(argument_tail: &str) -> Result<Request, ParseError> {
    let mut binary_mode_override = None;
    let mut ignore_case = false;
    let mut number_lines = false;
    let mut normalize_whitespace = false;
    let mut expand_tabs = true;
    let mut unicode = false;
    let mut include_offline = false;
    let mut abbreviated = false;
    let mut resync_window_lines = 100;
    let mut required_matching_lines = 2;
    let mut paths = Vec::new();
    for arg in decode_argument_words(argument_tail) {
        let upper = arg.to_ascii_uppercase();
        match upper.as_str() {
            "/B" => binary_mode_override = Some(true),
            "/L" => binary_mode_override = Some(false),
            "/C" => ignore_case = true,
            "/W" => normalize_whitespace = true,
            "/T" => expand_tabs = false,
            "/U" => {
                unicode = true;
                binary_mode_override = Some(false);
            }
            "/A" => abbreviated = true,
            "/OFF" | "/OFFLINE" => include_offline = true,
            "/N" => number_lines = true,
            _ if upper.starts_with("/LB") => {
                resync_window_lines = parse_line_count(&upper[3..])?;
            }
            _ if upper
                .strip_prefix('/')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) =>
            {
                required_matching_lines = parse_line_count(&upper[1..])?;
            }
            _ if is_switch_unless_existing_path(&arg) => {
                return Err(ParseError::Usage(format!("Unsupported FC option: {arg}")));
            }
            _ => paths.push(arg),
        }
    }
    let Ok([left, right]) = <[_; 2]>::try_from(paths) else {
        return Err(ParseError::Usage("FC requires two files".into()));
    };
    let text = text::Options {
        unicode,
        ignore_case,
        number_lines,
        normalize_whitespace,
        expand_tabs,
        abbreviated,
        resync_window_lines,
        required_matching_lines,
    };
    Ok(Request {
        left,
        right,
        binary_mode_override,
        include_offline,
        text,
    })
}

fn parse_line_count(operand: &str) -> io::Result<usize> {
    operand
        .parse::<usize>()
        .ok()
        .filter(|count| *count > 0)
        .ok_or_else(|| io::Error::other("Invalid FC line count"))
}

fn compare_pairs(shell: &Shell, streams: &mut Streams, request: &Request) -> io::Result<i32> {
    let left_files = filesystem::expand_operand(&shell.paths, &request.left, WildcardMode::Dos)?;
    let (left_parent, _) = filesystem::parent_pattern(&request.left);
    let (right_parent, right_mask) = filesystem::parent_pattern(&request.right);
    let right_heading = right_parent.to_uppercase();
    let right_heading_mask = right_mask.to_uppercase();
    let right_directory = shell.paths.resolve_path(right_parent)?;
    let left_parent = left_parent.to_uppercase();
    let mut status = 0;
    let mut opened_any = false;
    for path in left_files {
        if path.is_dir() || (!request.include_offline && is_offline(&path)) {
            continue;
        }
        opened_any = true;
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        let left_name = format!("{left_parent}{filename}");
        let Some(right_filename) = counterpart_name(&filename, right_mask) else {
            streams.write_stderr_line(&format!("{filename}      {right_heading_mask}"))?;
            streams.write_stderr_line("Could not expand second file name so as to match first")?;
            streams.write_stderr_line("")?;
            return Ok(-1);
        };
        let shown = counterpart_name(&filename, &right_heading_mask)
            .unwrap_or_else(|| right_filename.clone());
        let right_name = format!("{right_heading}{shown}");
        streams.write_stdout_line(&format!("Comparing files {left_name} and {right_name}"))?;
        let left = File::open(&path);
        let right = open_right(
            &right_directory.join(right_filename.trim_end_matches('.')),
            request.include_offline,
        );
        let result = match (left, right) {
            (Ok(left), Ok(right)) => {
                compare([(&left_name, left), (&right_name, right)], request, streams)?
            }
            (Err(error), _) => {
                write_open_error(streams, &left_name, error)?;
                None
            }
            (_, Err(error)) => {
                write_open_error(streams, &right_name, error)?;
                None
            }
        };
        status |= match result {
            Some(false) => {
                streams.write_stdout_line("FC: no differences encountered")?;
                streams.write_stdout_line("")?;
                0
            }
            Some(true) => 1,
            None => 2,
        };
    }
    if !opened_any {
        write_open_error(
            streams,
            &request.left.to_uppercase(),
            io::ErrorKind::NotFound.into(),
        )?;
        status |= 2;
    }
    Ok(status)
}

// FC treats the last source dot as the extension boundary. In each mask
// component, a star copies the remainder and ignores any following literals.
fn counterpart_name(filename: &str, mask: &str) -> Option<String> {
    fn substitute(source: &str, mask: &str) -> Option<String> {
        let mut source = source.chars();
        let mut result = String::new();
        for ch in mask.chars() {
            match ch {
                '*' => {
                    result.extend(source);
                    break;
                }
                '?' => result.push(source.next()?),
                _ => {
                    source.next()?;
                    result.push(ch);
                }
            }
        }
        Some(result)
    }

    if !filesystem::has_wildcards(mask) {
        return Some(mask.to_owned());
    }
    let (stem, extension) = filename.rsplit_once('.').unwrap_or((filename, ""));
    if stem.is_empty() {
        return None;
    }
    let (stem_mask, extension_mask) = mask.rsplit_once('.').unwrap_or((mask, "*"));
    let stem = substitute(stem, stem_mask)?;
    let extension = if filesystem::has_wildcards(extension_mask) {
        substitute(extension, extension_mask)?
    } else {
        extension_mask.to_owned()
    };
    Some(format!("{stem}.{extension}"))
}

fn open_right(path: &std::path::Path, include_offline: bool) -> io::Result<File> {
    if !include_offline && is_offline(path) {
        return Err(io::ErrorKind::NotFound.into());
    }
    match File::open(path) {
        Err(error) if cfg!(unix) && error.kind() == io::ErrorKind::NotFound => {
            let Some((parent, name)) = path.parent().zip(path.file_name()) else {
                return Err(error);
            };
            filesystem::directory_matches(
                parent,
                &filesystem::Wildcard::new(&name.to_string_lossy(), WildcardMode::Dos),
            )?
            .into_iter()
            .find(|path| path.is_file())
            .map_or(Err(error), File::open)
        }
        result => result,
    }
}

fn compare(
    [(left_name, left), (right_name, right)]: [(&str, File); 2],
    request: &Request,
    streams: &mut Streams,
) -> io::Result<Option<bool>> {
    let use_binary_mode = request.binary_mode_override.unwrap_or_else(|| {
        left_name.rsplit_once('.').is_some_and(|(_, ext)| {
            ["exe", "com", "sys", "obj", "lib", "bin"].contains(&ext.to_ascii_lowercase().as_str())
        })
    });
    if use_binary_mode {
        compare_binary(
            BufReader::new(left),
            BufReader::new(right),
            left_name,
            right_name,
            streams,
        )
    } else {
        text::compare(
            [(left_name, left), (right_name, right)],
            &request.text,
            streams,
        )
    }
}

fn compare_binary(
    left_reader: impl BufRead,
    right_reader: impl BufRead,
    left: &str,
    right: &str,
    streams: &mut Streams,
) -> io::Result<Option<bool>> {
    let result = compare_bytes(
        left_reader,
        right_reader,
        |offset, left_bytes, right_bytes| {
            for (index, (&x, &y)) in left_bytes.iter().zip(right_bytes).enumerate() {
                if x != y {
                    let location = offset + index as u64;
                    streams.write_stdout_line(&format!("{location:08X}: {x:02X} {y:02X}"))?;
                }
            }
            Ok(CompareFlow::Continue)
        },
    );
    let (longer, shorter) = match result {
        Ok(ByteComparison::Equal) => return Ok(Some(false)),
        Ok(ByteComparison::Different | ByteComparison::Stopped) => return Ok(Some(true)),
        Ok(ByteComparison::LeftLonger) => (left, right),
        Ok(ByteComparison::RightLonger) => (right, left),
        Err(CompareError::Left(error)) => {
            write_open_error(streams, left, error)?;
            return Ok(None);
        }
        Err(CompareError::Right(error)) => {
            write_open_error(streams, right, error)?;
            return Ok(None);
        }
        Err(CompareError::Report(error)) => return Err(error),
    };
    streams.write_stdout_line(&format!("FC: {longer} longer than {shorter}"))?;
    streams.write_stdout_line("")?;
    streams.write_stdout_line("")?;
    Ok(Some(true))
}

pub(super) fn write_open_error(
    streams: &mut Streams,
    operand: &str,
    error: io::Error,
) -> io::Result<()> {
    let description = if error.kind() == io::ErrorKind::NotFound {
        "No such file or folder".into()
    } else {
        error.to_string()
    };
    streams.write_stderr_line(&format!("FC: cannot open {operand} - {description}"))?;
    streams.write_stderr_line("")
}
