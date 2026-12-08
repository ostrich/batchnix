//! Byte-pattern semantics for Windows FINDSTR.

mod literals;
mod regex;

use std::sync::OnceLock;

use memchr::{memchr_iter, memchr2_iter, memmem::Finder};

use crate::io::oem437::{decode_byte, try_encode};
use literals::Literals;
use regex::Regex;

#[derive(Clone, Copy)]
pub enum Error {
    TooLong,
    RegexTooLong,
    ClassTableOverflow,
}

pub struct Pattern {
    matcher: Matcher,
    ignore_case: bool,
    start: bool,
    end: bool,
}

enum Matcher {
    Literal(Box<Finder<'static>>),
    AsciiInsensitive(Box<AsciiInsensitive>),
    Regex(Box<Regex>),
}

pub(super) struct PatternSet {
    individual: Vec<Pattern>,
    literal_list: Option<Literals>,
    folded_list: bool,
    fold: bool,
}

struct AsciiInsensitive {
    needle: Box<[u8]>,
    probe: usize,
}

impl AsciiInsensitive {
    fn new(needle: Vec<u8>) -> Self {
        // Prefer a letter less common in prose over the first letter, which
        // may be frequent in both the input and the search string.
        const FREQUENCY: &[u8] = b"etaoinshrdlucmfwypvbgkjqxz";
        let probe = needle
            .iter()
            .enumerate()
            .max_by_key(|&(_, byte)| FREQUENCY.iter().position(|letter| letter == byte))
            .map_or(0, |(index, _)| index);
        Self {
            needle: needle.into_boxed_slice(),
            probe,
        }
    }

    fn is_match(&self, line: &[u8], start: bool, end: bool) -> bool {
        let needle = &self.needle;
        let len = needle.len();
        if start {
            return line
                .get(..len)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle))
                && (!end || line.get(len) == Some(&b'\r'));
        }
        if end {
            return memchr_iter(b'\r', line).any(|position| {
                position
                    .checked_sub(len)
                    .is_some_and(|start| line[start..position].eq_ignore_ascii_case(needle))
            });
        }
        if len > line.len() {
            return false;
        }
        let window = &line[self.probe..=line.len() - len + self.probe];
        let byte = needle[self.probe];
        let verify = |start| line[start..start + len].eq_ignore_ascii_case(needle);
        if byte.is_ascii_alphabetic() {
            memchr2_iter(byte, byte.to_ascii_uppercase(), window).any(verify)
        } else {
            memchr_iter(byte, window).any(verify)
        }
    }
}

impl PatternSet {
    pub(super) fn new(mut individual: Vec<Pattern>, ignore_case: bool) -> Self {
        let literals = individual.iter().filter_map(Pattern::unanchored_literal);
        let literal_list = if literals.clone().take(8).count() == 8 {
            let set = Literals::new(literals);
            individual.retain(|pattern| pattern.unanchored_literal().is_none());
            Some(set)
        } else {
            None
        };
        let folded_list = literal_list.is_some() && ignore_case;
        let fold = folded_list || individual.iter().any(Pattern::needs_fold);
        Self {
            individual,
            literal_list,
            folded_list,
            fold,
        }
    }

    pub(super) fn is_match(&self, line: &[u8], virtual_eof: bool, folded: &mut Vec<u8>) -> bool {
        if self.fold {
            let table = fold_table();
            folded.clear();
            folded.extend(line.iter().map(|&byte| table[usize::from(byte)]));
        }
        self.literal_list
            .as_ref()
            .is_some_and(|literals| literals.is_match(if self.folded_list { folded } else { line }))
            || self
                .individual
                .iter()
                .any(|pattern| pattern.is_match(line, folded, virtual_eof))
    }
}

struct Term {
    atom: Atom,
    repeated: bool,
}

enum Atom {
    Bytes(ByteSet, bool),
    Start,
    End,
    WordStart,
    WordEnd,
}

#[derive(Default)]
struct ByteSet([u64; 4]);

impl ByteSet {
    fn set(&mut self, byte: u8) {
        self.0[usize::from(byte / 64)] |= 1 << (byte % 64);
    }

    fn insert(&mut self, byte: u8, ignore_case: bool) {
        self.set(byte);
        if ignore_case {
            let ch = decode_byte(byte);
            if let Some(other) = single_case(ch.to_lowercase()).and_then(try_encode) {
                self.set(other);
            }
            if let Some(other) = single_case(ch.to_uppercase()).and_then(try_encode) {
                self.set(other);
            }
        }
    }

    fn contains(&self, byte: u8) -> bool {
        self.0[usize::from(byte / 64)] & (1 << (byte % 64)) != 0
    }

    fn singleton(&self) -> Option<u8> {
        if self.0.iter().map(|word| word.count_ones()).sum::<u32>() != 1 {
            return None;
        }
        self.0
            .iter()
            .position(|&word| word != 0)
            .map(|index| (index * 64 + self.0[index].trailing_zeros() as usize) as u8)
    }

    fn ascii_case_pair(&self) -> Option<(u8, u8)> {
        if self.0[0] | self.0[2] | self.0[3] != 0 || self.0[1].count_ones() != 2 {
            return None;
        }
        let upper = 64 + self.0[1].trailing_zeros() as u8;
        let lower = upper.to_ascii_lowercase();
        (lower != upper && self.contains(lower)).then_some((upper, lower))
    }

    fn negate(&mut self) {
        for block in &mut self.0 {
            *block = !*block;
        }
        self.0[0] &= !((1 << b'\r') | (1 << b'\n'));
    }
}

// FINDSTR orders class ranges by its OEM collation. In particular it
// interleaves lowercase and uppercase letters rather than ordering ASCII.
const OEM437_RANK: [u8; 256] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 32, 33, 34, 35, 36, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20,
    21, 22, 23, 24, 25, 26, 30, 37, 38, 39, 40, 41, 42, 28, 43, 44, 45, 69, 46, 29, 47, 48, 140,
    143, 144, 146, 147, 148, 149, 150, 151, 152, 49, 50, 71, 72, 73, 51, 52, 155, 167, 169, 173,
    175, 182, 185, 187, 189, 195, 197, 199, 201, 204, 208, 216, 218, 220, 222, 225, 227, 234, 236,
    238, 240, 243, 53, 54, 55, 56, 57, 58, 154, 166, 168, 172, 174, 181, 184, 186, 188, 194, 196,
    198, 200, 202, 207, 215, 217, 219, 221, 224, 226, 233, 235, 237, 239, 242, 59, 60, 61, 62, 27,
    171, 231, 176, 159, 160, 158, 162, 170, 179, 180, 178, 193, 192, 191, 161, 163, 177, 164, 165,
    212, 213, 211, 230, 229, 241, 214, 232, 65, 66, 67, 68, 183, 157, 190, 210, 228, 205, 206, 156,
    209, 64, 84, 136, 142, 141, 63, 75, 76, 133, 134, 135, 90, 112, 113, 114, 98, 97, 115, 91, 99,
    107, 106, 105, 96, 100, 120, 116, 108, 88, 124, 109, 110, 103, 95, 123, 119, 111, 89, 127, 121,
    122, 117, 118, 102, 101, 93, 94, 126, 125, 104, 92, 132, 129, 130, 131, 128, 244, 223, 245,
    249, 251, 250, 138, 252, 254, 248, 255, 246, 153, 253, 247, 79, 81, 74, 83, 82, 85, 86, 77, 80,
    137, 70, 139, 78, 203, 145, 87, 31,
];

fn add_range(set: &mut ByteSet, start: u8, end: u8, ignore_case: bool) {
    let ranks = OEM437_RANK[start as usize]..=OEM437_RANK[end as usize];
    for (byte, rank) in OEM437_RANK.iter().enumerate() {
        if ranks.contains(rank) {
            set.insert(byte as u8, ignore_case);
        }
    }
}

impl Pattern {
    pub fn compile_bytes(
        mut bytes: Vec<u8>,
        literal: bool,
        ignore_case: bool,
        start: bool,
        end: bool,
    ) -> Result<Option<Self>, Error> {
        if bytes.len() > 511 {
            return Err(Error::TooLong);
        }
        let trailing_anchor = bytes.strip_suffix(b"$").is_some_and(|prefix| {
            prefix
                .iter()
                .rev()
                .take_while(|&&byte| byte == b'\\')
                .count()
                % 2
                == 0
        });
        if !literal && bytes.len() - usize::from(trailing_anchor) > 254 {
            return Err(Error::RegexTooLong);
        }
        let matcher = if literal || !bytes.iter().any(|byte| b"^$.*[\\".contains(byte)) {
            if ignore_case {
                let table = fold_table();
                bytes
                    .iter_mut()
                    .for_each(|byte| *byte = table[usize::from(*byte)]);
            }
            if ignore_case
                && !bytes.is_empty()
                && bytes.is_ascii()
                && fold_table()[128..].iter().all(|byte| !byte.is_ascii())
            {
                Matcher::AsciiInsensitive(Box::new(AsciiInsensitive::new(bytes)))
            } else {
                Matcher::Literal(Box::new(Finder::new(&bytes).into_owned()))
            }
        } else {
            let Some(terms) = parse(&bytes, ignore_case)? else {
                return Ok(None);
            };
            Matcher::Regex(Box::new(Regex::new(&terms, start, end)))
        };
        Ok(Some(Self {
            matcher,
            ignore_case,
            start,
            end,
        }))
    }

    fn unanchored_literal(&self) -> Option<&[u8]> {
        if self.start || self.end {
            return None;
        }
        match &self.matcher {
            Matcher::Literal(finder) => Some(finder.needle()),
            Matcher::AsciiInsensitive(literal) => Some(&literal.needle),
            Matcher::Regex(_) => None,
        }
    }

    fn needs_fold(&self) -> bool {
        self.ignore_case && matches!(self.matcher, Matcher::Literal(_))
    }

    pub fn is_match(&self, line: &[u8], folded: &[u8], virtual_eof: bool) -> bool {
        match &self.matcher {
            Matcher::Literal(finder) => {
                let line = if self.ignore_case { folded } else { line };
                let needle = finder.needle();
                if self.start {
                    line.starts_with(needle)
                        && (!self.end || line.get(needle.len()) == Some(&b'\r'))
                } else if self.end {
                    memchr::memchr_iter(b'\r', line).any(|end| line[..end].ends_with(needle))
                } else {
                    finder.find(line).is_some()
                }
            }
            Matcher::AsciiInsensitive(literal) => literal.is_match(line, self.start, self.end),
            Matcher::Regex(regex) => regex.is_match(line, virtual_eof),
        }
    }
}

fn parse(pattern: &[u8], ignore_case: bool) -> Result<Option<Vec<Term>>, Error> {
    let mut cursor = 0;
    let mut classes = 0;
    let mut terms = Vec::new();
    while let Some(&byte) = pattern.get(cursor) {
        let first = cursor == 0;
        cursor += 1;
        let atom = match byte {
            b'^' if first => Atom::Start,
            b'$' if cursor == pattern.len() => Atom::End,
            b'*' => return Ok(None),
            b'.' => {
                let mut set = ByteSet::default();
                set.negate();
                Atom::Bytes(set, true)
            }
            b'[' => {
                classes += 1;
                if classes > 16 {
                    return Err(Error::TooLong);
                }
                let Some((class, eof)) = parse_class(pattern, &mut cursor, ignore_case) else {
                    return Ok(None);
                };
                Atom::Bytes(class, eof)
            }
            b'\\' => {
                let Some(&escaped) = pattern.get(cursor) else {
                    return Ok(None);
                };
                cursor += 1;
                match escaped {
                    b'<' if first => Atom::WordStart,
                    b'>' if cursor == pattern.len() => Atom::WordEnd,
                    _ => literal_atom(escaped, ignore_case),
                }
            }
            _ => literal_atom(byte, ignore_case),
        };
        let repeated = pattern.get(cursor) == Some(&b'*');
        if repeated {
            if matches!(atom, Atom::Start | Atom::End) {
                return Ok(None);
            }
            cursor += 1;
        }
        terms.push(Term { atom, repeated });
    }
    if classes == 16 {
        return Err(Error::ClassTableOverflow);
    }
    Ok(Some(terms))
}

fn literal_atom(byte: u8, ignore_case: bool) -> Atom {
    let mut set = ByteSet::default();
    set.insert(byte, ignore_case);
    Atom::Bytes(set, false)
}

fn parse_class(pattern: &[u8], cursor: &mut usize, ignore_case: bool) -> Option<(ByteSet, bool)> {
    let mut set = ByteSet::default();
    let negative = pattern.get(*cursor) == Some(&b'^');
    *cursor += usize::from(negative);
    while let Some(&byte) = pattern.get(*cursor) {
        if byte == b']' {
            *cursor += 1;
            if negative {
                set.negate();
            }
            return Some((set, negative));
        }
        let start = class_byte(pattern, cursor)?;
        if pattern.get(*cursor) == Some(&b'-')
            && pattern.get(*cursor + 1).is_some_and(|&byte| byte != b']')
        {
            *cursor += 1;
            let end = class_byte(pattern, cursor)?;
            add_range(&mut set, start, end, ignore_case);
        } else {
            set.insert(start, ignore_case);
        }
    }
    None
}

fn class_byte(pattern: &[u8], cursor: &mut usize) -> Option<u8> {
    let byte = *pattern.get(*cursor)?;
    *cursor += 1;
    if byte == b'\\' {
        let escaped = *pattern.get(*cursor)?;
        *cursor += 1;
        Some(escaped)
    } else {
        Some(byte)
    }
}

#[cfg(test)]
impl Atom {
    fn advance(&self, line: &[u8], position: usize, virtual_eof: bool) -> Option<usize> {
        match self {
            Self::Bytes(set, eof) => match line.get(position) {
                Some(&byte) if set.contains(byte) => Some(position + 1),
                None if *eof && virtual_eof => Some(position),
                _ => None,
            },
            Self::Start => (position == 0).then_some(position),
            Self::End => (line.get(position) == Some(&b'\r')).then_some(position),
            Self::WordStart => (position == 0 || !word(line[position - 1])).then_some(position),
            Self::WordEnd => line
                .get(position)
                .map_or(virtual_eof, |&byte| !word(byte))
                .then_some(position),
        }
    }
}

fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || byte == b'_'
        || matches!(byte, 128..=154 | 159..=167 | 171..=172 | 225 | 252..=253)
}

fn single_case(mut chars: impl Iterator<Item = char>) -> Option<char> {
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

fn fold_oem437(byte: u8) -> u8 {
    if byte.is_ascii() {
        return byte.to_ascii_lowercase();
    }
    single_case(decode_byte(byte).to_lowercase())
        .and_then(try_encode)
        .unwrap_or(byte)
}

pub fn fold_table() -> &'static [u8; 256] {
    static TABLE: OnceLock<[u8; 256]> = OnceLock::new();
    TABLE.get_or_init(|| std::array::from_fn(|byte| fold_oem437(byte as u8)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_groups_keep_oem_folding_and_mix_with_regexes() {
        let needles: &[&[u8]] = &[
            b"Alpha", b"Half", b"Fall", b"Phone", b"Foxtrot", b"Bravo", b"Lime", b"\x90cho",
        ];
        let mut patterns: Vec<_> = needles
            .iter()
            .map(|needle| {
                Pattern::compile_bytes(needle.to_vec(), true, true, false, false)
                    .ok()
                    .flatten()
                    .unwrap()
            })
            .collect();
        patterns.push(
            Pattern::compile_bytes(b"^log[0-9]$".to_vec(), false, true, false, false)
                .ok()
                .flatten()
                .unwrap(),
        );
        let patterns = PatternSet::new(patterns, true);
        assert!(patterns.literal_list.is_some());
        let mut folded = Vec::new();
        assert!(patterns.is_match(b"prefix \x82CHO suffix", false, &mut folded));
        assert!(patterns.is_match(b"prefix FOXTROT suffix", false, &mut folded));
        assert!(patterns.is_match(b"LOG9\r", false, &mut folded));
        assert!(!patterns.is_match(b"LOG9 prefix", false, &mut folded));
    }
}
