//! Write sorted batches of records (runs) to temporary files, then merge
//! them without opening too many files at once.

use std::cmp::Ordering;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use super::{Record, Request, compare_keys, sort_records};
#[cfg(test)]
use crate::shell::Shell;

const MERGE_FAN_IN: usize = 32;

pub(super) struct RunFiles {
    scratch: tempfile::TempDir,
    paths: Vec<PathBuf>,
}

impl RunFiles {
    pub(super) fn new(temporary: &Path) -> io::Result<Self> {
        Ok(Self {
            scratch: tempfile::tempdir_in(temporary)?,
            paths: Vec::new(),
        })
    }

    pub(super) fn spill(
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

    pub(super) fn finish(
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

// Each run offers its next record. Compare them in pairs and remember
// which run lost at each branch. After emitting the winner, we only need
// to compare its next record with the losers along the same path.
// The incoming record wins ties. This determines the spelling /UNIQUE keeps.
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
    // Insert run 0 last so it wins the first comparison if all keys tie.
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
        let request = Request::parse(&Shell::new()?, vec!["/+3".into(), "/UNIQUE".into()])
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
