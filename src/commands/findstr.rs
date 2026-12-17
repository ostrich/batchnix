//! FINDSTR option handling and file search using the CMD byte-pattern dialect.

mod options;
mod pattern;

use std::{
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write},
};

use super::options::is_switch_unless_existing_path;
use crate::filesystem::{self, Wildcard, WildcardMode};
use crate::io::{
    Stream, Streams,
    records::{self, Record},
};
use crate::shell::{ExecutionResult, Shell};
use options::Request;
use pattern::{Error, Pattern, PatternSet};

const CLASS_TABLE_OVERFLOW: i32 = 0xC000_0409_u32 as i32;
const ACCESS_VIOLATION_STATUS: i32 = 0xC000_0005_u32 as i32;

pub(super) fn run(
    shell: &mut Shell,
    arguments: crate::syntax::ArgumentTail<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    match search(shell, arguments, streams) {
        Ok(status) => shell.complete_with_status(status),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Err(error),
        Err(error) => {
            write_line(streams.stderr().clone(), format_args!("{error}"))?;
            shell.complete_with_status(2)
        }
    }
}

fn write_line(mut output: impl Write, line: std::fmt::Arguments<'_>) -> io::Result<()> {
    output.write_fmt(line)?;
    output.write_all(b"\r\n")
}

fn open_list(shell: &Shell, operand: &str, description: &str) -> io::Result<Stream> {
    shell
        .paths
        .resolve_path(operand)
        .and_then(File::open)
        .map(Stream::file)
        .map_err(|_| io::Error::other(format!("FINDSTR: Cannot read {description} from {operand}")))
}

fn is_stdin_list(operand: &str) -> bool {
    matches!(operand, "/" | "-")
}

fn scan_list(
    source: impl Read,
    stop_at_sub: bool,
    mut visit: impl FnMut(usize, &[u8]) -> io::Result<bool>,
) -> io::Result<()> {
    records::scan(source, |number, line| {
        let eof = if stop_at_sub {
            memchr::memchr(0x1a, line)
        } else {
            None
        };
        let entry = &line[..eof.unwrap_or(line.len())];
        let entry = entry.strip_suffix(b"\n").unwrap_or(entry);
        let entry = entry.strip_suffix(b"\r").unwrap_or(entry);
        if eof == Some(0) {
            return Ok(false);
        }
        Ok(visit(number, entry)? && eof.is_none())
    })
}

fn unicode_input(
    prefix: &[u8],
    name: Option<&str>,
    quiet: bool,
    streams: &Streams,
) -> io::Result<bool> {
    let unicode = matches!(prefix, [0xff, 0xfe, ..] | [0xfe, 0xff, ..]);
    if unicode && !quiet {
        let input = match name {
            Some(name) => format!("input file {name}"),
            None => "input".to_owned(),
        };
        write_line(
            streams.stderr().clone(),
            format_args!("FINDSTR: Warning - {input} is in Unicode format."),
        )?;
    }
    Ok(unicode)
}

fn search(
    shell: &Shell,
    arguments: crate::syntax::ArgumentTail<'_>,
    streams: &mut Streams,
) -> io::Result<i32> {
    let request = match Request::parse(arguments, &mut streams.stderr().clone()) {
        Ok(request) => request,
        Err(options::Error::InvalidColor) => return Ok(1),
        Err(options::Error::Io(error)) => return Err(error),
    };
    let mut patterns = Vec::new();
    let mut add_pattern = |bytes: Vec<u8>, literal_by_default| {
        match Pattern::compile_bytes(
            bytes,
            request.literal_mode_override.unwrap_or(literal_by_default),
            request.ignore_case,
            request.match_line_start || request.match_whole_line,
            request.match_line_end || request.match_whole_line,
        ) {
            Ok(Some(pattern)) => patterns.push(pattern),
            Ok(None) => {}
            Err(Error::TooLong) => {
                return Err(io::Error::other("FINDSTR: Search string too long."));
            }
            Err(Error::RegexTooLong) => return Err(io::Error::other("FINDSTR: Out of memory")),
            Err(Error::ClassTableOverflow) => return Ok(false),
        }
        Ok(true)
    };
    for (text, literal) in &request.patterns {
        if !add_pattern(
            crate::io::encoding::encode(shell.active_page(), text),
            *literal,
        )? {
            return Ok(CLASS_TABLE_OVERFLOW);
        }
    }
    if let Some(operand) = &request.pattern_file {
        let source = if is_stdin_list(operand) {
            streams.stdin().clone()
        } else {
            open_list(shell, operand, "strings")?
        };
        let warning_name = (!is_stdin_list(operand)).then_some("\r\n");
        let mut unicode = false;
        let mut keep_going = true;
        scan_list(source, false, |number, entry| {
            if number == 1 {
                unicode = unicode_input(entry, warning_name, request.quiet_unicode, streams)?;
                if unicode {
                    return Ok(false);
                }
            }
            if !entry.is_empty() {
                let end = memchr::memchr(0, entry).unwrap_or(entry.len());
                keep_going = add_pattern(entry[..end].to_vec(), false)?;
            }
            Ok(keep_going)
        })?;
        if unicode {
            return Ok(1);
        }
        if !keep_going {
            return Ok(CLASS_TABLE_OVERFLOW);
        }
        if patterns.is_empty() {
            return Err(io::Error::other("FINDSTR: No search strings"));
        }
    }
    if patterns.is_empty() {
        return Ok(1);
    }
    let patterns = PatternSet::new(patterns, request.ignore_case);
    let color = request.color.filter(|_| streams.stdout().is_terminal());
    let mut search = Search {
        output: BufWriter::new(streams.stdout().clone()),
        color,
        streams,
        request: &request,
        patterns: &patterns,
    };
    let result = search.run(shell);
    search.output.flush()?;
    result
}

struct Search<'a> {
    output: BufWriter<Stream>,
    color: Option<u8>,
    streams: &'a mut Streams,
    request: &'a Request,
    patterns: &'a PatternSet,
}

impl Search<'_> {
    fn run(&mut self, shell: &Shell) -> io::Result<i32> {
        let mut matched = false;
        if let Some(operand) = &self.request.file_list {
            let stdin = is_stdin_list(operand);
            let source = if stdin {
                self.streams.stdin().clone()
            } else {
                open_list(shell, operand, "file list")?
            };
            scan_list(source, stdin, |_, entry| {
                let name = String::from_utf8_lossy(entry);
                if name.is_empty() || name.contains('"') || filesystem::has_wildcards(&name) {
                    self.cannot_open(&name)?;
                } else if let Ok(path) = shell.paths.resolve_path(&name)
                    && path.is_file()
                {
                    matched |= self.file(&path, &name, true)?;
                } else {
                    self.cannot_open(&name)?;
                }
                Ok(true)
            })?;
        }

        if self.request.directories.is_empty() {
            for operand in &self.request.files {
                matched |= self.operand(&shell.paths, operand, true)?;
            }
            if self.request.file_list.is_none() && self.request.files.is_empty() {
                matched = self.stdin()?;
            }
        } else {
            if self.request.files.is_empty() {
                return Ok(ACCESS_VIOLATION_STATUS);
            }
            let mut paths = shell.paths.clone();
            for directory in &self.request.directories {
                write_line(&mut self.output, format_args!("  {directory}:"))?;
                // Each /D entry starts from the caller's directory, even after a failed lookup.
                paths.clone_from(&shell.paths);
                if paths.change_working_dir(directory, true).is_err() {
                    self.cannot_open(directory)?;
                    continue;
                }
                for operand in &self.request.files {
                    matched |= self.operand(&paths, operand, false)?;
                }
            }
        }
        Ok(i32::from(!matched))
    }

    fn cannot_open(&mut self, operand: &str) -> io::Result<()> {
        self.output.flush()?;
        write_line(
            self.streams.stderr().clone(),
            format_args!("FINDSTR: Cannot open {operand}"),
        )
    }

    fn operand(
        &mut self,
        shell_paths: &filesystem::ShellPaths,
        operand: &str,
        report_missing: bool,
    ) -> io::Result<bool> {
        let (parent, pattern) = filesystem::parent_pattern(operand);
        let wildcard = filesystem::has_wildcards(pattern);
        let prefix = self.request.file_list.is_some()
            || self.request.files.len() > 1
            || wildcard
            || self.request.recursive
            || self.request.filenames_only;
        if !self.request.recursive && !wildcard && !operand.eq_ignore_ascii_case("nul") {
            let path = shell_paths.resolve_path(operand)?;
            if path.is_file() {
                let path = filesystem::long_filename(path);
                let name = filesystem::matched_operand_name(operand, &path);
                return self.file(&path, &name, prefix);
            }
            if report_missing {
                self.cannot_open(operand)?;
            }
            return Ok(false);
        }
        let paths = if self.request.recursive {
            let root = shell_paths.resolve_path(parent)?;
            let mask = Wildcard::new(pattern, WildcardMode::Dos);
            let mut paths = Vec::new();
            if root.is_dir() {
                filesystem::walk(&root, &mut |_, listing| {
                    paths.extend(listing.matches(&mask)?);
                    Ok(())
                })?;
            }
            paths
                .into_iter()
                .filter(|path| path.is_file())
                .map(|path| {
                    let relative = path.strip_prefix(&root).unwrap_or(&path);
                    let relative = relative.to_string_lossy().replace('/', "\\");
                    (format!("{parent}{relative}"), path)
                })
                .collect()
        } else {
            filesystem::expand_operand(shell_paths, operand, WildcardMode::Dos)?
                .into_iter()
                .filter(|path| path.is_file())
                .map(|path| (filesystem::matched_operand_name(operand, &path), path))
                .collect::<Vec<_>>()
        };
        if paths.is_empty() && report_missing {
            self.cannot_open(operand)?;
        }
        let mut matched = false;
        for (name, path) in paths {
            matched |= self.file(&path, &name, prefix)?;
        }
        Ok(matched)
    }

    fn file(&mut self, path: &std::path::Path, name: &str, prefix: bool) -> io::Result<bool> {
        if !self.request.include_offline && filesystem::is_offline(path) {
            return Ok(false);
        }
        let Ok(mut input) = File::open(path) else {
            self.cannot_open(name)?;
            return Ok(false);
        };
        if self.request.skip_binary {
            if !copy_printable(&input, io::sink())? {
                return Ok(false);
            }
            input.rewind()?;
        }
        self.read_matches(input, Some(name), prefix)
    }

    fn stdin(&mut self) -> io::Result<bool> {
        let input = self.streams.stdin().clone();
        if self.request.skip_binary {
            let mut saved = tempfile::tempfile()?;
            if !copy_printable(input, &mut saved)? {
                return Ok(false);
            }
            saved.rewind()?;
            return self.read_matches(saved, None, false);
        }
        self.read_matches(input, None, false)
    }

    fn read_matches(
        &mut self,
        source: impl Read,
        name: Option<&str>,
        prefix_name: bool,
    ) -> io::Result<bool> {
        let mut folded = Vec::new();
        let mut terminated = Vec::new();
        let mut matched = false;
        let mut offset = 0;
        records::scan_records(source, |record| {
            let Record::Line(line_number, line) = record else {
                // Flush matches before reading again. The process feeding us input
                // may be waiting to see our output before it writes more.
                if !self.output.buffer().is_empty() {
                    self.output.flush()?;
                }
                return Ok(true);
            };
            if line_number == 1 {
                if !self.request.quiet_unicode
                    && matches!(line, [0xff, 0xfe, ..] | [0xfe, 0xff, ..])
                {
                    self.output.flush()?;
                }
                unicode_input(line, name, self.request.quiet_unicode, self.streams)?;
            }
            let line_offset = offset;
            offset += line.len();
            let unterminated = !line.ends_with(b"\n");
            let append_ending = name.is_none() && unterminated;
            // If stdin ends without a newline, Windows FINDSTR ignores a
            // one-byte final line and adds CRLF to longer ones. Include the
            // added carriage return when testing the end of the line.
            if append_ending && line.len() < 2 {
                return Ok(false);
            }
            let raw = if append_ending {
                terminated.extend_from_slice(line);
                terminated.push(b'\r');
                terminated.as_slice()
            } else {
                line.strip_suffix(b"\n").unwrap_or(line)
            };
            let virtual_eof = name.is_some() && unterminated && !raw.ends_with(b"\r");
            if self.patterns.is_match(raw, virtual_eof, &mut folded) != self.request.invert_match {
                matched = true;
                if let Some(name) = name.filter(|_| self.request.filenames_only) {
                    write_line(&mut self.output, format_args!("{name}"))?;
                    return Ok(false);
                }
                self.write_match(
                    name.filter(|_| prefix_name),
                    line_number,
                    line_offset,
                    line,
                    append_ending,
                )?;
            }
            Ok(true)
        })?;
        Ok(matched)
    }

    fn write_match(
        &mut self,
        name: Option<&str>,
        line_number: usize,
        offset: usize,
        line: &[u8],
        append_ending: bool,
    ) -> io::Result<()> {
        let number_lines = self.request.number_lines;
        let byte_offsets = self.request.byte_offsets;
        if name.is_some() || number_lines || byte_offsets {
            let write_prefix = |output: &mut dyn Write| -> io::Result<()> {
                if let Some(name) = name {
                    write!(output, "{name}:")?;
                }
                if number_lines {
                    write!(output, "{line_number}:")?;
                }
                if byte_offsets {
                    write!(output, "{offset}:")?;
                }
                Ok(())
            };
            if self.color.is_some() {
                self.output.flush()?;
                crate::io::terminal::with_dos_colors(
                    self.output.get_mut(),
                    self.color,
                    write_prefix,
                )?;
            } else {
                write_prefix(&mut self.output)?;
            }
        }
        let output = &mut self.output;
        output.write_all(line)?;
        if append_ending {
            output.write_all(b"\r\n")?;
        }
        Ok(())
    }
}

fn copy_printable(input: impl Read, mut saved: impl Write) -> io::Result<bool> {
    let mut input = BufReader::new(input);
    loop {
        let bytes = input.fill_buf()?;
        if bytes.is_empty() {
            return Ok(true);
        }
        if bytes
            .iter()
            .any(|byte| matches!(byte, 1..=7 | 14..=25 | 27..=31))
        {
            return Ok(false);
        }
        saved.write_all(bytes)?;
        let len = bytes.len();
        input.consume(len);
    }
}
