//! SORT record ordering, bounded in-memory runs, and ordered merging.

mod collation;
mod memory;
mod ordering;
mod records;

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use super::options::{is_switch_unless_existing_path, require_operand};
use crate::io::file::input;
use crate::io::{Stream, Streams};
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::decode_argument_words;
use memory::{RecordAdmission, WindowsRunBudget};
use records::Records;

const DEFAULT_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const MIN_RECORD_BYTES: usize = 128;
const MERGE_FAN_IN: usize = 32;
// Windows includes each resource's CRLF before the text-mode CRT adds a newline.
const ADJUSTED_MEMORY: &[u8] =
    b"Warning: the specified memory size is too low and will be adjusted to the minimum.\r\r\n\r\n";
const MEMORY_EXHAUSTED: &[u8] = b"Not enough main memory to complete the sort.\r\r\n\r\n";

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let request = match Request::parse(shell, argument_tail) {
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

    // Delay opening /O until all input has been accepted. Invalid records and
    // memory failures leave any existing output intact, and input can share its path.
    let output = match request.output_path.as_ref() {
        Some(path) => Stream::file(File::create(path)?),
        None => streams.stdout().clone(),
    };
    let ending = output.line_ending_bytes();
    let mut output = BufWriter::new(output);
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
    fn parse(shell: &Shell, argument_tail: &str) -> Result<Self, ParseError> {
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
        let mut args = decode_argument_words(argument_tail).into_iter();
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
                _ if is_switch_unless_existing_path(&arg) || request.input_path.is_some() => {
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

struct RunFiles {
    scratch: tempfile::TempDir,
    paths: Vec<PathBuf>,
}

impl RunFiles {
    fn new(temporary: &Path) -> io::Result<Self> {
        Ok(Self {
            scratch: tempfile::tempdir_in(temporary)?,
            paths: Vec::new(),
        })
    }

    fn spill(
        &mut self,
        records: &mut Vec<Record>,
        bytes: &[u8],
        request: &Request,
    ) -> io::Result<()> {
        let path = self.scratch.path().join(self.paths.len().to_string());
        write_run(&path, records, bytes, request)?;
        self.paths.push(path);
        Ok(())
    }

    fn finish(
        mut self,
        request: &Request,
        emit: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut pass = 0;
        while self.paths.len() > MERGE_FAN_IN {
            let mut next = Vec::new();
            for batch in self.paths.chunks(MERGE_FAN_IN) {
                let path = self.scratch.path().join(format!("{pass}-{}", next.len()));
                let mut writer = BufWriter::new(File::create(&path)?);
                merge(batch, request, |line| write_record(&mut writer, line))?;
                writer.flush()?;
                for source in batch {
                    std::fs::remove_file(source)?;
                }
                next.push(path);
            }
            self.paths = next;
            pass += 1;
        }
        merge(&self.paths, request, emit)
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
            // Stock SORT keeps offsets in two adjacent partitions, growing
            // backwards. Adding a short record displaces the last regular
            // offset to the front of the regular partition.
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

fn write_run(
    path: &Path,
    records: &mut Vec<Record>,
    bytes: &[u8],
    request: &Request,
) -> io::Result<()> {
    sort_records(records, bytes, request);
    let mut writer = BufWriter::new(File::create(path)?);
    for record in records.drain(..) {
        write_record(&mut writer, record.line(bytes))?;
    }
    writer.flush()
}

fn write_record(output: &mut impl Write, line: &[u8]) -> io::Result<()> {
    output.write_all(line)?;
    output.write_all(b"\n")
}

#[derive(Default)]
struct RunHead {
    key: Vec<u8>,
    line: Vec<u8>,
    active: bool,
}

impl RunHead {
    fn read_next(&mut self, reader: &mut impl BufRead) -> io::Result<()> {
        self.line.clear();
        self.active = reader.read_until(b'\n', &mut self.line)? != 0;
        if self.active {
            self.line.pop();
            self.key.clear();
            self.key
                .extend(self.line.iter().map(u8::to_ascii_lowercase));
        }
        Ok(())
    }

    fn compare(&self, other: &Self, request: &Request) -> Ordering {
        other.active.cmp(&self.active).then_with(|| {
            let order = compare_keys(&self.key, &other.key, request.column, request.c_locale);
            if request.reverse {
                order.reverse()
            } else {
                order
            }
        })
    }
}

// Each branch keeps the run that lost its last comparison. Advancing a
// winner replays its path to the root. Equal keys favor the advancing run,
// which determines the spelling emitted by /UNIQUE.
struct MergeTree {
    losers: Vec<Option<usize>>,
}

impl MergeTree {
    fn advance(&mut self, mut run: usize, heads: &[RunHead], request: &Request) -> Option<usize> {
        let mut branch = (run + heads.len()) / 2;
        while branch != 0 {
            let slot = &mut self.losers[branch];
            let Some(loser) = slot else {
                *slot = Some(run);
                return None;
            };
            if heads[run].compare(&heads[*loser], request).is_gt() {
                std::mem::swap(&mut run, loser);
            }
            branch /= 2;
        }
        heads[run].active.then_some(run)
    }
}

fn merge(
    paths: &[PathBuf],
    request: &Request,
    mut emit: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut readers = paths
        .iter()
        .map(|path| File::open(path).map(BufReader::new))
        .collect::<io::Result<Vec<_>>>()?;
    let mut heads = Vec::with_capacity(readers.len());
    for reader in &mut readers {
        let mut head = RunHead::default();
        head.read_next(reader)?;
        heads.push(head);
    }
    let mut tree = MergeTree {
        losers: vec![None; heads.len()],
    };
    if heads.is_empty() {
        return Ok(());
    }
    // Seed the challengers before playing run zero's opening record.
    for run in 1..heads.len() {
        tree.advance(run, &heads, request);
    }
    let mut winner = tree.advance(0, &heads, request);
    let mut previous = Vec::new();
    let mut emitted = false;
    while let Some(run) = winner {
        let head = &mut heads[run];
        if !request.unique || !emitted || previous != head.key {
            emit(&head.line)?;
            if request.unique {
                std::mem::swap(&mut previous, &mut head.key);
                emitted = true;
            }
        }
        head.read_next(&mut readers[run])?;
        winner = tree.advance(run, &heads, request);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_merge_keeps_distinct_records_with_equal_column_keys() -> io::Result<()> {
        let temporary = tempfile::tempdir()?;
        let mut runs = RunFiles::new(temporary.path())?;
        let request = Request::parse(&Shell::new()?, "/+3 /UNIQUE")
            .unwrap_or_else(|_| panic!("expected valid SORT request"));
        for index in 0..=MERGE_FAN_IN {
            let path = runs.scratch.path().join(index.to_string());
            let contents = if index == 0 {
                b"\nB:alpha\nZ:BETA\n".as_slice()
            } else {
                b"\nA:ALPHA\nb:ALPHA\nz:beta\n"
            };
            std::fs::write(&path, contents)?;
            runs.paths.push(path);
        }

        let scratch = runs.scratch.path().to_owned();
        let mut output = Vec::new();
        runs.finish(&request, |line| {
            output.push(line.to_ascii_lowercase());
            Ok(())
        })?;

        assert_eq!(output, [b"".as_slice(), b"a:alpha", b"b:alpha", b"z:beta"]);
        assert!(!scratch.exists());
        Ok(())
    }
}
