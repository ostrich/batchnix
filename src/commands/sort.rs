//! SORT record ordering, bounded in-memory runs, and ordered merging.

mod collation;
mod memory;
mod ordering;
mod records;
mod runs;

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;

use super::options::{is_switch_unless_existing_path, require_operand};
use crate::io::file::input;
use crate::io::{Stream, Streams};
use crate::shell::{ExecutionResult, Shell};
use memory::{RecordAdmission, WindowsRunBudget};
use records::Records;
use runs::RunFiles;

const DEFAULT_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const MIN_RECORD_BYTES: usize = 128;
// Windows includes each resource's CRLF before the text-mode CRT adds a newline.
const ADJUSTED_MEMORY: &[u8] =
    b"Warning: the specified memory size is too low and will be adjusted to the minimum.\r\r\n\r\n";
const MEMORY_EXHAUSTED: &[u8] = b"Not enough main memory to complete the sort.\r\r\n\r\n";

pub(super) fn run(
    shell: &mut Shell,
    arguments: Vec<String>,
    streams: &mut Streams,
) -> ExecutionResult {
    let request = match Request::parse(shell, arguments) {
        Ok(request) => request,
        Err(ParseError::Usage(message)) => {
            streams.stderr().clone().write_all(message)?;
            return shell.complete_with_status(1);
        }
        Err(ParseError::Io(error)) => return Err(error),
    };
    let source = if let Some((operand, path)) = &request.input_path {
        match File::open(path) {
            Ok(file) => Stream::file(file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                write!(
                    streams.stderr().clone(),
                    "{operand}The system cannot find the file specified.\r\r\n"
                )?;
                return shell.complete_with_status(1);
            }
            Err(error) => return Err(error),
        }
    } else {
        input(None, streams)?
    };
    let mut reader = Records::new(source)?;
    let mut records = Vec::new();
    let mut run_files = None;
    let mut bytes = Vec::new();
    let mut line = Vec::new();
    let record_capacity = request.record_limit_bytes.max(MIN_RECORD_BYTES);
    let mut windows_budget = request.memory_limit_bytes.map(|limit| {
        WindowsRunBudget::new(
            limit,
            request.record_limit_bytes,
            request.unique,
            request.c_locale,
        )
    });
    if windows_budget
        .as_ref()
        .is_some_and(WindowsRunBudget::raised_minimum)
    {
        streams.stderr().clone().write_all(ADJUSTED_MEMORY)?;
    }
    loop {
        match reader.read(&mut line, record_capacity) {
            Ok(false) => break,
            Ok(true) => {}
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                streams.stderr().clone().write_all(
                    b"Input record exceeds maximum length.  Specify larger maximum.\r\r\n\r\n",
                )?;
                return shell.complete_with_status(1);
            }
            Err(error) => return Err(error),
        }
        let spill = match windows_budget
            .as_mut()
            .map(|budget| budget.push_record(line.len()))
        {
            Some(RecordAdmission::Exhausted) => {
                streams.stderr().clone().write_all(MEMORY_EXHAUSTED)?;
                return shell.complete_with_status(1);
            }
            Some(RecordAdmission::NextRun) => true,
            Some(RecordAdmission::Fits) => false,
            None => {
                !records.is_empty()
                    && bytes.len()
                        + records.len() * 2 * std::mem::size_of::<Record>()
                        + line.len() * 2
                        + 2 * std::mem::size_of::<Record>()
                        >= DEFAULT_MEMORY_BYTES
            }
        };
        if spill {
            let files = match &mut run_files {
                Some(files) => files,
                None => run_files.insert(RunFiles::new(&request.temporary)?),
            };
            files.spill(&mut records, &bytes, &request)?;
            bytes.clear();
        }
        records.push(Record {
            start: bytes.len(),
            len: line.len(),
        });
        bytes.extend_from_slice(&line);
        bytes.extend(line.iter().map(u8::to_ascii_lowercase));
        line.clear();
    }
    drop(reader);

    // Wait until all input has been read before opening the output file.
    // This lets `/O` name the input file and protects existing output if
    // a record is invalid or we run out of memory.
    let output = match request.output_path.as_ref() {
        Some(path) => Stream::file(File::create(path)?),
        None => streams.stdout().clone(),
    };
    let ending = output.line_ending_bytes();
    let mut output = BufWriter::with_capacity(64 * 1024, output);
    let mut emit = |line: &[u8]| {
        output.write_all(line)?;
        output.write_all(ending)
    };
    if let Some(mut files) = run_files {
        if !records.is_empty() {
            files.spill(&mut records, &bytes, &request)?;
        }
        drop(records);
        drop(bytes);
        files.finish(&request, emit)?;
    } else {
        sort_records(&mut records, &bytes, &request);
        for record in records {
            emit(record.line(&bytes))?;
        }
    }
    output.flush()?;
    shell.complete_with_status(0)
}

enum ParseError {
    Io(io::Error),
    Usage(&'static [u8]),
}

impl From<io::Error> for ParseError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

struct Request {
    reverse: bool,
    unique: bool,
    c_locale: bool,
    column: usize,
    record_limit_bytes: usize,
    memory_limit_bytes: Option<usize>,
    temporary: PathBuf,
    input_path: Option<(String, PathBuf)>,
    output_path: Option<PathBuf>,
}

impl Request {
    fn parse(shell: &Shell, arguments: Vec<String>) -> Result<Self, ParseError> {
        let mut request = Self {
            reverse: false,
            unique: false,
            c_locale: false,
            column: 0,
            record_limit_bytes: 4096,
            memory_limit_bytes: None,
            temporary: std::env::temp_dir(),
            input_path: None,
            output_path: None,
        };
        let mut args = arguments.into_iter();
        while let Some(arg) = args.next() {
            let upper = arg.to_ascii_uppercase();
            match upper.as_str() {
                "/R" | "/REVERSE" => request.reverse = true,
                "/UNIQUE" => request.unique = true,
                "/L" | "/LOCALE" => {
                    if !require_operand(&mut args, &arg)?.eq_ignore_ascii_case("C") {
                        return Err(io::Error::other("Invalid locale").into());
                    }
                    request.c_locale = true;
                }
                "/REC" | "/RECORD_MAXIMUM" => {
                    request.record_limit_bytes = require_operand(&mut args, &arg)?
                        .parse::<usize>()
                        .ok()
                        .filter(|limit| (1..=65_535).contains(limit))
                        .ok_or_else(|| io::Error::other("Invalid record length"))?;
                }
                "/M" | "/MEMORY" => {
                    request.memory_limit_bytes = Some(
                        require_operand(&mut args, &arg)?
                            .parse::<usize>()
                            .ok()
                            .and_then(|limit| limit.checked_mul(1024))
                            .filter(|limit| *limit > 0)
                            .ok_or_else(|| io::Error::other("Invalid memory limit"))?,
                    );
                }
                "/T" | "/TEMPORARY" => {
                    request.temporary = shell
                        .paths
                        .resolve_path(&require_operand(&mut args, &arg)?)?;
                }
                "/O" | "/OUTPUT" => {
                    request.output_path = Some(
                        shell
                            .paths
                            .resolve_path(&require_operand(&mut args, &arg)?)?,
                    );
                }
                _ if upper.starts_with("/+") => {
                    request.column = arg[2..]
                        .parse::<usize>()
                        .ok()
                        .and_then(|n| n.checked_sub(1))
                        .ok_or(ParseError::Usage(
                            b"Sort position must be greater than zero.\r\r\n\r\n",
                        ))?;
                }
                _ if is_switch_unless_existing_path(&arg)
                    || request.input_path.is_some()
                    || super::compact::group(&arg, |p| {
                        matches!(
                            p,
                            "R" | "REVERSE" | "UNIQUE" | "L" | "M" | "O" | "T" | "REC"
                        )
                    }) =>
                {
                    return Err(ParseError::Usage(b"Invalid switch.\r\r\n\r\n"));
                }
                _ => {
                    let path = shell.paths.resolve_path(&arg)?;
                    request.input_path = Some((arg, path));
                }
            }
        }
        Ok(request)
    }
}

struct Record {
    start: usize,
    len: usize,
}

impl Record {
    fn line<'a>(&self, bytes: &'a [u8]) -> &'a [u8] {
        &bytes[self.start..self.start + self.len]
    }

    fn key<'a>(&self, bytes: &'a [u8]) -> &'a [u8] {
        let offset = self.start + self.len;
        &bytes[offset..offset + self.len]
    }
}

fn compare_keys(left: &[u8], right: &[u8], column: usize, c_locale: bool) -> Ordering {
    let compare = if c_locale {
        <[u8]>::cmp
    } else {
        collation::compare
    };
    if column == 0 {
        return compare(left, right);
    }
    let left_suffix = left.get(column..).unwrap_or_default();
    let right_suffix = right.get(column..).unwrap_or_default();
    compare(left_suffix, right_suffix).then_with(|| compare(left, right))
}

fn sort_records(records: &mut Vec<Record>, bytes: &[u8], request: &Request) {
    let short_count = partition_record_offsets(records, request.column);
    let compare = |a: &Record, b: &Record| {
        let (left, right) = if request.reverse { (b, a) } else { (a, b) };
        compare_keys(
            left.key(bytes),
            right.key(bytes),
            request.column,
            request.c_locale,
        )
    };
    let (short, regular) = records.split_at_mut(short_count);
    ordering::sort(short, compare);
    ordering::sort(regular, compare);
    if request.reverse {
        records.rotate_left(short_count);
    }
    if request.unique {
        records.dedup_by(|a, b| a.key(bytes) == b.key(bytes));
    }
}

fn partition_record_offsets(records: &mut Vec<Record>, column: usize) -> usize {
    if records.iter().all(|record| record.len > column) {
        records.reverse();
        return 0;
    }
    let mut regular = VecDeque::new();
    for record in std::mem::take(records) {
        if record.len <= column {
            // Windows SORT stores short and regular records in two groups
            // that grow backwards. A short record takes the last regular
            // record's slot, moving that regular record to the front.
            // Here we rotate the other way because we reverse both groups below.
            if let Some(displaced) = regular.pop_front() {
                regular.push_back(displaced);
            }
            records.push(record);
        } else {
            regular.push_back(record);
        }
    }
    let short_count = records.len();
    records.reverse();
    records.extend(regular.into_iter().rev());
    short_count
}
