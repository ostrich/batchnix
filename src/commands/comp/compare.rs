//! Pair operands and report byte differences for COMP.

use std::{
    fs::File,
    io::{self, Write},
    path::PathBuf,
};

use super::{Display, Options, diagnostic};
use crate::{
    filesystem::{self, Wildcard, WildcardMode, counterpart_name, has_wildcards, is_offline},
    io::{
        Streams,
        file::{ByteComparison, CompareError, CompareFlow, compare_chunks, comparison_reader},
    },
    shell::Shell,
};

pub(super) fn pairs(
    shell: &Shell,
    streams: &mut Streams,
    left: &str,
    right: &str,
    options: &Options,
) -> io::Result<i32> {
    if left.is_empty() || right.is_empty() {
        return cannot_open(streams, "");
    }
    let left_mask = operand_mask(shell, left);
    let right = operand_mask(shell, right);
    let (parent, mask) = filesystem::parent_pattern(&right);
    let mut status = None;
    let mut skipped_offline = false;
    let files = left_files(shell, &left_mask);
    for path in files.unwrap_or_default() {
        if !path.is_file() {
            continue;
        }
        if !options.offline && is_offline(&path) {
            skipped_offline = true;
            continue;
        }
        let left_name = filesystem::matched_operand_name(&left_mask, &path);
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        let Some(name) = counterpart_name(&filename, mask) else {
            streams.write_stdout_line(&format!("{left_name}      {right}"))?;
            return diagnostic(
                streams,
                "Could not expand second file name so as to match first",
            );
        };
        let right_name = format!("{parent}{name}");
        streams.write_stdout_line(&format!("Comparing {left_name} and {right_name}..."))?;
        let right_path = resolve_right(shell, right_name.trim_end_matches('.'));
        if !options.offline && right_path.as_ref().is_ok_and(|path| is_offline(path)) {
            skipped_offline = true;
            continue;
        }
        let result = match (File::open(path), right_path.and_then(File::open)) {
            (Ok(left), Ok(right)) => {
                compare(left, right, [&left_name, &right_name], options, streams)?
            }
            (Err(_), _) => cannot_open(streams, &left_name)?,
            (_, Err(_)) => cannot_open(streams, &right_name)?,
        };
        status = Some(status.unwrap_or(0).max(result));
    }
    if skipped_offline {
        streams.write_stdout_line("Files with offline attribute were skipped.")?;
        streams.write_stdout_line("Use /OFFLINE for not skipping such files.")?;
        return Ok(2);
    }
    status.map_or_else(|| cannot_open(streams, left), Ok)
}

fn operand_mask(shell: &Shell, operand: &str) -> String {
    if shell
        .paths
        .resolve_case_insensitive(operand)
        .is_ok_and(|path| path.is_dir())
    {
        let separator = if operand.ends_with(['/', '\\', ':']) {
            ""
        } else {
            "\\"
        };
        format!("{operand}{separator}*.*")
    } else {
        operand.to_owned()
    }
}

fn left_files(shell: &Shell, operand: &str) -> io::Result<Vec<PathBuf>> {
    let (parent, mask) = filesystem::parent_pattern(operand);
    if has_wildcards(mask) {
        let directory = shell.paths.resolve_case_insensitive(parent)?;
        return filesystem::directory_matches(&directory, &Wildcard::new(mask, WildcardMode::Dos));
    }
    Ok(vec![filesystem::long_filename(
        shell.paths.resolve_case_insensitive(operand)?,
    )])
}

fn resolve_right(shell: &Shell, name: &str) -> io::Result<PathBuf> {
    let path = shell.paths.resolve_case_insensitive(name)?;
    if !path.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(path)
}

fn cannot_open(streams: &mut Streams, name: &str) -> io::Result<i32> {
    diagnostic(streams, &format!("Can't find/open file: {name}"))
}

fn compare(
    left: File,
    right: File,
    names: [&str; 2],
    options: &Options,
    streams: &mut Streams,
) -> io::Result<i32> {
    let sizes = [left.metadata()?.len(), right.metadata()?.len()];
    // Stock COMP rejects unequal sizes before examining bytes unless a line
    // limit is active. See comp-torture.compare.size and comp-torture.compare.prefix.
    if options.limit == 0 && sizes[0] != sizes[1] {
        streams.write_stdout_line("Files are different sizes.")?;
        streams.write_stdout_line("")?;
        return Ok(1);
    }

    let mut lines = 0;
    let mut mismatches = 0;
    let result = compare_chunks(
        comparison_reader(left),
        comparison_reader(right),
        options.lines,
        |offset, left, right| {
            for (index, (&a, &b)) in left.iter().zip(right).enumerate() {
                if a != b && !(options.ignore_case && a.eq_ignore_ascii_case(&b)) {
                    let position = if options.lines {
                        format!("LINE {}", lines + 1)
                    } else {
                        format!("OFFSET {:X}", offset + index as u64)
                    };
                    streams.write_stdout_line(&format!("Compare error at {position}"))?;
                    write_byte(streams, 1, a, options.display)?;
                    write_byte(streams, 2, b, options.display)?;
                    mismatches += 1;
                    if mismatches == 10 {
                        streams.write_stdout_line("10 mismatches - ending compare")?;
                        streams.write_stdout_line("")?;
                        return Ok(CompareFlow::Stop);
                    }
                }
                // COMP advances the line number on a CR from the left input. A lone LF
                // leaves the count unchanged, as in comp-torture.compare.lf.
                lines += u64::from(a == b'\r');
                if lines == options.limit && options.limit != 0 {
                    return Ok(CompareFlow::Stop);
                }
            }
            Ok(CompareFlow::Continue)
        },
    );
    match result {
        Err(CompareError::Left(_)) => return cannot_open(streams, names[0]),
        Err(CompareError::Right(_)) => return cannot_open(streams, names[1]),
        Err(CompareError::Report(error)) => return Err(error),
        Ok(ByteComparison::LeftLonger | ByteComparison::RightLonger) if options.limit != 0 => {
            let file = if sizes[0] < sizes[1] { 1 } else { 2 };
            streams.write_stdout_line("")?;
            return diagnostic(streams, &format!("File{file} only has {lines} lines"));
        }
        Ok(ByteComparison::LeftLonger | ByteComparison::RightLonger) => {
            streams.write_stdout_line("Files are different sizes.")?;
            streams.write_stdout_line("")?;
            return Ok(1);
        }
        _ => {}
    }
    if mismatches == 0 {
        streams.write_stdout_line("Files compare OK")?;
        streams.write_stdout_line("")?;
    }
    Ok(i32::from(mismatches != 0))
}

fn write_byte(streams: &mut Streams, file: u8, byte: u8, display: Display) -> io::Result<()> {
    match display {
        Display::Hex => streams.write_stdout_line(&format!("file{file} = {byte:X}")),
        Display::Decimal => streams.write_stdout_line(&format!("file{file} = {byte}")),
        Display::Character => write_character(streams, file, byte),
    }
}

fn write_character(streams: &mut Streams, file: u8, byte: u8) -> io::Result<()> {
    if byte == 0 {
        return streams.write_stdout_line(&format!("file{file} = "));
    }
    #[cfg(windows)]
    let ch = crate::platform::code_page::console_byte(byte);
    #[cfg(not(windows))]
    let ch = if streams.code_page == 65001 {
        Some(char::from(byte))
    } else {
        crate::io::encoding::decode(streams.code_page, &[byte])
            .chars()
            .next()
    };
    let Some(ch) = ch else {
        return streams.write_stdout_line(&format!("file{file} = "));
    };

    if streams.stdout().is_terminal() {
        return streams.write_stdout_line(&format!("file{file} = {ch}"));
    }

    let mut utf8 = [0; 4];
    let character = ch.encode_utf8(&mut utf8);
    // COMP writes these diagnostics in the ANSI page when redirected.
    #[cfg(windows)]
    let encoded = crate::platform::code_page::encode_lossy(
        character,
        crate::platform::code_page::ansi_code_page(),
    )?;
    #[cfg(not(windows))]
    let (encoded, _, failed) = encoding_rs::WINDOWS_1252.encode(character);
    #[cfg(not(windows))]
    let encoded = if failed {
        std::borrow::Cow::Borrowed(&b"?"[..])
    } else {
        encoded
    };

    let output = streams.stdout_mut();
    write!(output, "file{file} = ")?;
    output.write_all(&encoded)?;
    output.write_line_ending()
}
