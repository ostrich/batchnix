//! Buffered line scanning with optional notifications at buffer boundaries.

use std::io::{self, BufRead, BufReader, Read};

pub(crate) fn scan(
    source: impl Read,
    mut visit: impl FnMut(usize, &[u8]) -> io::Result<bool>,
) -> io::Result<()> {
    scan_records(source, |record| match record {
        Record::Line(number, line) => visit(number, line),
        Record::EndOfBuffer => Ok(true),
    })
}

pub(crate) enum Record<'a> {
    /// A one-based line number and its original bytes, including LF if present.
    Line(usize, &'a [u8]),
    /// The current read buffer was consumed. A partial line may carry over.
    EndOfBuffer,
}

/// Read until the input ends or the callback returns false. At `EndOfBuffer`,
/// the caller can flush pending output before waiting for more input.
pub(crate) fn scan_records(
    source: impl Read,
    mut visit: impl FnMut(Record<'_>) -> io::Result<bool>,
) -> io::Result<()> {
    let mut reader = BufReader::new(source);
    let mut partial = Vec::new();
    let mut number = 0;
    loop {
        let chunk = match reader.fill_buf() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if chunk.is_empty() {
            if !partial.is_empty() {
                visit(Record::Line(number + 1, &partial))?;
            }
            break;
        }
        let mut start = 0;
        for end in memchr::memchr_iter(b'\n', chunk) {
            let bytes = &chunk[start..=end];
            // Most lines fit inside the read buffer and can be passed through directly.
            // Only a line split across buffers needs to be assembled in scratch storage.
            let line = if partial.is_empty() {
                bytes
            } else {
                partial.extend_from_slice(bytes);
                &partial
            };
            number += 1;
            if !visit(Record::Line(number, line))? {
                return Ok(());
            }
            partial.clear();
            start = end + 1;
        }
        partial.extend_from_slice(&chunk[start..]);
        let len = chunk.len();
        reader.consume(len);
        if !visit(Record::EndOfBuffer)? {
            break;
        }
    }
    Ok(())
}
