//! File and stream operations shared by commands.

use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
};

use crate::io::{Stream, Streams};

pub(crate) fn input(path: Option<PathBuf>, streams: &Streams) -> io::Result<Stream> {
    match path {
        Some(path) => Ok(Stream::file(File::open(path)?)),
        None => Ok(streams.stdin().clone()),
    }
}

// Binary comparisons read both files sequentially. Larger reads amortize
// filesystem calls while keeping memory bounded independently of file size.
pub(crate) fn comparison_reader(file: File) -> BufReader<File> {
    BufReader::with_capacity(128 * 1024, file)
}

pub(crate) fn same_file_contents(left: &Path, right: &Path) -> io::Result<bool> {
    let left = comparison_reader(fs::File::open(left)?);
    let right = comparison_reader(fs::File::open(right)?);
    match compare_bytes(left, right, |_, _, _| Ok(CompareFlow::Stop)) {
        Ok(ByteComparison::Equal) => Ok(true),
        Ok(_) => Ok(false),
        Err(
            CompareError::Left(error) | CompareError::Right(error) | CompareError::Report(error),
        ) => Err(error),
    }
}

pub(crate) enum CompareFlow {
    Continue,
    Stop,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ByteComparison {
    Equal,
    Different,
    LeftLonger,
    RightLonger,
    Stopped,
}

#[derive(Debug)]
pub(crate) enum CompareError {
    Left(io::Error),
    Right(io::Error),
    Report(io::Error),
}

/// Report differences at the same byte position in both files. One reader
/// may return more bytes than the other, so compare only as many as both
/// have ready and leave the rest for the next read.
pub(crate) fn compare_bytes(
    left: impl BufRead,
    right: impl BufRead,
    unequal: impl FnMut(u64, &[u8], &[u8]) -> io::Result<CompareFlow>,
) -> Result<ByteComparison, CompareError> {
    compare_chunks(left, right, false, unequal)
}

/// A caller counting lines needs to see newlines even in matching chunks.
pub(crate) fn compare_chunks(
    mut left: impl BufRead,
    mut right: impl BufRead,
    visit_equal: bool,
    mut visit: impl FnMut(u64, &[u8], &[u8]) -> io::Result<CompareFlow>,
) -> Result<ByteComparison, CompareError> {
    let mut byte_offset = 0;
    let mut different = false;
    loop {
        let left_chunk = left.fill_buf().map_err(CompareError::Left)?;
        let right_chunk = right.fill_buf().map_err(CompareError::Right)?;
        let count = left_chunk.len().min(right_chunk.len());
        if count == 0 {
            return Ok(match (left_chunk.is_empty(), right_chunk.is_empty()) {
                (false, true) => ByteComparison::LeftLonger,
                (true, false) => ByteComparison::RightLonger,
                _ if different => ByteComparison::Different,
                _ => ByteComparison::Equal,
            });
        }
        let left_chunk = &left_chunk[..count];
        let right_chunk = &right_chunk[..count];
        let equal = left_chunk == right_chunk;
        different |= !equal;
        if (visit_equal || !equal)
            && let CompareFlow::Stop =
                visit(byte_offset, left_chunk, right_chunk).map_err(CompareError::Report)?
        {
            return Ok(ByteComparison::Stopped);
        }
        byte_offset += count as u64;
        left.consume(count);
        right.consume(count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_across_different_buffer_boundaries() {
        let left = BufReader::with_capacity(2, &b"abcdefgh"[..]);
        let right = BufReader::with_capacity(3, &b"abcdeXg"[..]);
        let mut offsets = Vec::new();
        let result = compare_bytes(left, right, |offset, a, b| {
            offsets.extend(
                a.iter()
                    .zip(b)
                    .enumerate()
                    .filter(|(_, (x, y))| x != y)
                    .map(|(index, _)| offset + index as u64),
            );
            Ok(CompareFlow::Continue)
        })
        .unwrap();
        assert_eq!(offsets, [5]);
        assert_eq!(result, ByteComparison::LeftLonger);
    }
}
