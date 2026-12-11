//! Streaming text comparison for FC.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};

use encoding_rs::WINDOWS_1252;

use super::write_open_error;
use crate::io::Streams;

pub(super) struct Options {
    pub unicode: bool,
    pub ignore_case: bool,
    pub number_lines: bool,
    pub normalize_whitespace: bool,
    pub expand_tabs: bool,
    pub abbreviated: bool,
    pub resync_window_lines: usize,
    pub required_matching_lines: usize,
}

struct Line {
    number: usize,
    original: String,
    normalized: Option<String>,
}

impl Line {
    fn new(number: usize, mut original: String, options: &Options) -> Self {
        if options.expand_tabs && original.contains('\t') {
            let mut output = String::new();
            let mut column = 0;
            for ch in original.chars() {
                if ch == '\t' {
                    let spaces = 8 - column % 8;
                    output.extend(std::iter::repeat_n(' ', spaces));
                    column += spaces;
                } else {
                    output.push(ch);
                    column += ch.len_utf16();
                }
            }
            original = output;
        }
        let mut normalized = if options.normalize_whitespace {
            let mut words = original
                .split(|ch: char| (ch.is_whitespace() && ch != '\u{85}') || ch == '\u{180e}')
                .filter(|word| !word.is_empty());
            let mut output = words.next().unwrap_or_default().to_owned();
            for word in words {
                output.push(' ');
                output.push_str(word);
            }
            Some(output)
        } else {
            None
        };
        if options.ignore_case {
            if let Some(text) = &mut normalized {
                text.make_ascii_lowercase();
            } else if original.bytes().any(|byte| byte.is_ascii_uppercase()) {
                normalized = Some(original.to_ascii_lowercase());
            }
        }
        Self {
            number,
            original,
            normalized,
        }
    }

    // FC can ignore case or whitespace when comparing lines. Keep the
    // original text and line number so the report shows what was in the file.
    fn key(&self) -> &str {
        self.normalized.as_deref().unwrap_or(&self.original)
    }
}

struct Input<'a> {
    name: &'a str,
    source: BufReader<File>,
    pending: VecDeque<Line>,
    previous: Option<Line>,
    lines_read: usize,
    eof: bool,
    bytes: Vec<u8>,
    units: Vec<u16>,
}

impl<'a> Input<'a> {
    fn new((name, source): (&'a str, File)) -> Self {
        Self {
            name,
            source: BufReader::new(source),
            pending: VecDeque::new(),
            previous: None,
            lines_read: 0,
            eof: false,
            bytes: Vec::new(),
            units: Vec::new(),
        }
    }

    fn fill(&mut self, count: usize, options: &Options, streams: &mut Streams) -> io::Result<bool> {
        // Count every line we read against the buffer limit, even when /W
        // makes us skip a blank line.
        for _ in self.pending.len()..count {
            if self.eof {
                break;
            }
            let line = if options.unicode {
                self.read_unicode(self.lines_read == 0)
            } else {
                self.read_bytes()
            };
            match line {
                Ok(Some(text)) => {
                    self.lines_read += 1;
                    let line = Line::new(self.lines_read, text, options);
                    if !options.normalize_whitespace || !line.key().is_empty() {
                        self.pending.push_back(line);
                    }
                }
                Ok(None) => self.eof = true,
                Err(error) => {
                    write_open_error(streams, self.name, error)?;
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn read_bytes(&mut self) -> io::Result<Option<String>> {
        self.bytes.clear();
        if self.source.read_until(b'\n', &mut self.bytes)? == 0 {
            return Ok(None);
        }
        if self.bytes.last() == Some(&b'\n') {
            self.bytes.pop();
            if self.bytes.last() == Some(&b'\r') {
                self.bytes.pop();
            }
        }
        Ok(Some(String::from_utf8_lossy(&self.bytes).into_owned()))
    }

    fn read_unicode(&mut self, first: bool) -> io::Result<Option<String>> {
        self.units.clear();
        loop {
            let bytes = self.source.fill_buf()?;
            if bytes.is_empty() {
                break;
            }
            if bytes.len() == 1 {
                // The two bytes of a UTF-16 code unit can land in separate
                // buffers. Read both before decoding it.
                let mut pair = [0; 2];
                match self.source.read_exact(&mut pair) {
                    Ok(()) => {
                        self.units.push(u16::from_le_bytes(pair));
                        if pair == [b'\n', 0] {
                            break;
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
                    Err(error) => return Err(error),
                }
                continue;
            }
            let pairs = bytes.as_chunks::<2>().0;
            let newline = pairs.iter().position(|pair| *pair == [b'\n', 0]);
            let count = newline.map_or(pairs.len(), |index| index + 1);
            self.units
                .extend(pairs[..count].iter().copied().map(u16::from_le_bytes));
            self.source.consume(count * 2);
            if newline.is_some() {
                break;
            }
        }
        let units = if first {
            self.units.strip_prefix(&[0xfeff]).unwrap_or(&self.units)
        } else {
            &self.units
        };
        if units.is_empty() {
            return Ok(None);
        }
        let units = units
            .strip_suffix(&[10])
            .map_or(units, |line| line.strip_suffix(&[13]).unwrap_or(line));
        Ok(Some(String::from_utf16_lossy(units)))
    }

    fn advance(&mut self, count: usize) {
        if count > 0 {
            self.previous = self.pending.drain(..count).next_back();
        }
    }

    fn print(
        &self,
        count: usize,
        context: bool,
        options: &Options,
        streams: &mut Streams,
    ) -> io::Result<()> {
        streams.write_stdout_line(&format!("***** {}", self.name))?;
        let previous = self.previous.as_ref().filter(|_| context);
        let lines = previous.into_iter().chain(self.pending.iter().take(count));
        let total = count + usize::from(previous.is_some());
        for (index, line) in lines.enumerate() {
            if options.abbreviated && total > 3 && index > 0 && index + 1 < total {
                if index == 1 {
                    streams.write_stdout_line("...")?;
                }
            } else {
                let output = streams.stdout_mut();
                if options.number_lines {
                    write!(output, "{:>5}:  ", line.number)?;
                }
                if options.unicode {
                    let (bytes, _, _) = WINDOWS_1252.encode(&line.original);
                    output.write_all(&bytes)?;
                } else {
                    output.write_all(line.original.as_bytes())?;
                }
                output.write_line_ending()?;
            }
        }
        Ok(())
    }
}

pub(super) fn compare(
    [left, right]: [(&str, File); 2],
    options: &Options,
    streams: &mut Streams,
) -> io::Result<Option<bool>> {
    let mut a = Input::new(left);
    let mut b = Input::new(right);
    let mut different = false;
    let capacity = options.resync_window_lines;
    loop {
        if !a.fill(capacity, options, streams)? || !b.fill(capacity, options, streams)? {
            return Ok(None);
        }
        let equal = a
            .pending
            .iter()
            .zip(&b.pending)
            .take_while(|(left, right)| left.key() == right.key())
            .count();
        let mismatch = equal < a.pending.len().min(b.pending.len());
        a.advance(equal);
        b.advance(equal);
        if a.pending.is_empty() && b.pending.is_empty() {
            if equal == 0 {
                break;
            }
            continue;
        }
        different = true;
        // When the lines first differ, FC shows the last matching line for
        // context if we have one. That leaves one fewer slot to look ahead
        // for the next match.
        let context = mismatch && equal != 0;
        let window = capacity.saturating_sub(usize::from(context)).max(1);
        if !a.fill(window, options, streams)? || !b.fill(window, options, streams)? {
            return Ok(None);
        }
        let aligned = resync(
            a.pending.make_contiguous(),
            b.pending.make_contiguous(),
            context,
            options.required_matching_lines,
        );
        if aligned.is_none()
            && (a.pending.len() + usize::from(context) >= capacity
                || b.pending.len() + usize::from(context) >= capacity)
        {
            streams.write_stdout_line("Resync Failed.  Files are too different.")?;
        }
        a.print(
            aligned.map_or(a.pending.len(), |(left, _)| left + 1),
            context,
            options,
            streams,
        )?;
        b.print(
            aligned.map_or(b.pending.len(), |(_, right)| right + 1),
            context,
            options,
            streams,
        )?;
        streams.write_stdout_line("*****")?;
        streams.write_stdout_line("")?;
        let Some((left, right)) = aligned else { break };
        a.advance(left);
        b.advance(right);
    }
    Ok(Some(different))
}

fn resync(left: &[Line], right: &[Line], context: bool, required: usize) -> Option<(usize, usize)> {
    let first = usize::from(!context);
    if left.len() <= first || right.len() <= first {
        return None;
    }
    let mut positions = HashMap::<&str, Vec<usize>>::new();
    for (index, line) in right.iter().enumerate().skip(first) {
        positions.entry(line.key()).or_default().push(index);
    }
    // Windows FC starts looking for a match at slot 1. Slot 0 holds
    // either the previous matching line or the first differing line.
    let context = usize::from(context);
    let left_len = left.len() + context;
    let right_len = right.len() + context;
    let mut best = None;
    for (x, line) in left.iter().enumerate().skip(first) {
        let left_index = x + context;
        let cyclic = left_index >= right_len;
        if let Some(indices) = positions.get(line.key()) {
            for &y in indices {
                if x == 0 && y == 0 {
                    continue;
                }
                let right_index = y + context;
                let outer = left_index.max(right_index);
                if best.is_some_and(|((best_outer, _, _), _, _)| outer > best_outer) {
                    break;
                }
                let (inner, inner_len, right_outer) = if left_index >= right_index {
                    (right_index, right_len, false)
                } else {
                    (left_index, left_len, true)
                };
                let priority = (outer, resync_step(outer, inner, inner_len), right_outer);
                if best.is_some_and(|(score, _, _)| priority >= score) {
                    if !cyclic {
                        break;
                    }
                    continue;
                }
                // If either buffer ends early, FC accepts a shorter match
                // as long as every line we could compare matched.
                if left[x..]
                    .iter()
                    .zip(&right[y..])
                    .take(required)
                    .all(|(a, b)| a.key() == b.key())
                {
                    best = Some((priority, x, y));
                    if !cyclic {
                        break;
                    }
                }
            }
        }
    }
    best.map(|(_, x, y)| (x, y))
}

fn resync_step(outer: usize, inner: usize, inner_len: usize) -> usize {
    if outer < inner_len {
        return inner - 1;
    }
    // When several lines match, pick the one Windows FC would try first.
    // At distance d, FC tries d positions in the other buffer. If that
    // buffer is shorter, the search wraps around, counting one slot past
    // the end as a miss. Sum the earlier steps (1 + ... + d-1) to find
    // where this round starts without repeating the whole search.
    let start = |d: usize| d as u128 * (d - 1) as u128 / 2;
    let phase = (start(outer) - start(inner_len)) % inner_len as u128;
    ((inner as u128 - 1 + inner_len as u128 - phase) % inner_len as u128) as usize
}
