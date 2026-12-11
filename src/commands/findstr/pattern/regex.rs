//! Match FINDSTR patterns by tracking many possible positions at once.
//! Each bit marks a position we could have reached in the pattern.

use memchr::{memchr, memchr2, memmem::Finder};

use super::{Atom, Term, word};

pub(super) struct Regex {
    program: Program,
    required: Required,
    line_start: bool,
    word_start: bool,
    end: End,
    standalone_word_end: bool,
}

enum Program {
    Short(ByteProgram<1>),
    Long(Box<ByteProgram<4>>),
}

enum Required {
    None,
    Byte(u8),
    Either(u8, u8),
    Run(Box<Finder<'static>>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Anywhere,
    CarriageReturn,
    Word,
}

struct ByteProgram<const WORDS: usize> {
    byte_masks: Box<[[u64; WORDS]]>,
    repeated: [u64; WORDS],
    skips: Vec<Skip<WORDS>>,
    initial: [u64; WORDS],
    eof: [u64; WORDS],
    accept_word: usize,
    accept_bit: u64,
}

struct Skip<const WORDS: usize> {
    mask: [u64; WORDS],
    distance: usize,
}

impl Regex {
    pub(super) fn new(mut terms: &[Term], line_start: bool, line_end: bool) -> Self {
        let standalone_word_end =
            matches!(terms.first().map(|term| &term.atom), Some(Atom::WordEnd));
        let mut line_start = line_start;
        let mut word_start = false;
        if let Some(first) = terms.first() {
            match first.atom {
                Atom::Start => {
                    line_start = true;
                    terms = &terms[1..];
                }
                Atom::WordStart => {
                    word_start = !first.repeated;
                    terms = &terms[1..];
                }
                _ => {}
            }
        }
        let mut end = if line_end {
            End::CarriageReturn
        } else {
            End::Anywhere
        };
        if let Some(last) = terms.last() {
            match last.atom {
                Atom::End => {
                    end = End::CarriageReturn;
                    terms = &terms[..terms.len() - 1];
                }
                Atom::WordEnd => {
                    if !line_end {
                        end = End::Word;
                    }
                    terms = &terms[..terms.len() - 1];
                }
                _ => {}
            }
        }
        let required = Required::new(terms);
        let program = if terms.len() < 64 {
            Program::Short(ByteProgram::new(terms))
        } else {
            Program::Long(Box::new(ByteProgram::new(terms)))
        };
        Self {
            program,
            required,
            line_start,
            word_start,
            end,
            standalone_word_end,
        }
    }

    pub(super) fn is_match(&self, line: &[u8], virtual_eof: bool) -> bool {
        if !self.required.present_in(line) {
            return false;
        }
        match &self.program {
            Program::Short(program) => program.is_match(line, virtual_eof, self),
            Program::Long(program) => program.is_match(line, virtual_eof, self),
        }
    }
}

impl Required {
    fn new(terms: &[Term]) -> Self {
        let mut run = Vec::new();
        let mut longest = Vec::new();
        let mut either = None;
        for term in terms {
            let Atom::Bytes(set, false) = &term.atom else {
                run.clear();
                continue;
            };
            if term.repeated {
                run.clear();
                continue;
            }
            if let Some(byte) = set.singleton() {
                run.push(byte);
                if run.len() > longest.len() {
                    longest.clone_from(&run);
                }
            } else {
                run.clear();
                either = set.ascii_case_pair().or(either);
            }
        }
        match (longest.as_slice(), either) {
            ([] | [_], Some((a, b))) => Self::Either(a, b),
            ([byte], None) => Self::Byte(*byte),
            ([], None) => Self::None,
            (run, _) => Self::Run(Box::new(Finder::new(run).into_owned())),
        }
    }

    fn present_in(&self, line: &[u8]) -> bool {
        match self {
            Self::None => true,
            Self::Byte(byte) => memchr(*byte, line).is_some(),
            Self::Either(a, b) => memchr2(*a, *b, line).is_some(),
            Self::Run(finder) => finder.find(line).is_some(),
        }
    }
}

impl<const WORDS: usize> ByteProgram<WORDS> {
    fn new(terms: &[Term]) -> Self {
        let mut byte_masks = vec![[0; WORDS]; 256].into_boxed_slice();
        let mut repeated = [0; WORDS];
        let mut longest_repeat = 0;
        let mut repeat_length = 0;
        for (index, term) in terms.iter().enumerate() {
            let Atom::Bytes(set, _) = &term.atom else {
                unreachable!("only consuming terms remain")
            };
            let word = index / 64;
            let bit = 1 << (index % 64);
            for (byte, mask) in byte_masks.iter_mut().enumerate() {
                if set.contains(byte as u8) {
                    mask[word] |= bit;
                }
            }
            if term.repeated {
                repeated[word] |= bit;
                repeat_length += 1;
                longest_repeat = longest_repeat.max(repeat_length);
            } else {
                repeat_length = 0;
            }
        }
        // In `a*b*c`, both a and b can occur zero times, so we can jump
        // straight to c. Precompute jumps of 1, 2, 4, ... terms. Combining
        // them lets us skip any number of consecutive starred terms.
        let mut skips = Vec::new();
        let mut distance = 1;
        while distance <= longest_repeat {
            let mut mask = [0; WORDS];
            for (index, run) in terms.windows(distance).enumerate() {
                if run.iter().all(|term| term.repeated) {
                    mask[index / 64] |= 1 << (index % 64);
                }
            }
            skips.push(Skip { mask, distance });
            distance *= 2;
        }
        // Reaching the position just after the final term means we have
        // matched the whole pattern. Reserve one extra bit for that position.
        let accept_word = terms.len() / 64;
        let accept_bit = 1 << (terms.len() % 64);
        let mut eof = [0; WORDS];
        eof[accept_word] = accept_bit;
        for (index, term) in terms.iter().enumerate().rev() {
            if term.repeated || matches!(term.atom, Atom::Bytes(_, true)) {
                eof[index / 64] |= 1 << (index % 64);
            } else {
                break;
            }
        }
        let mut program = Self {
            byte_masks,
            repeated,
            skips,
            initial: [0; WORDS],
            eof,
            accept_word,
            accept_bit,
        };
        program.initial[0] = 1;
        program.initial = program.close(program.initial);
        program
    }

    fn close(&self, mut states: [u64; WORDS]) -> [u64; WORDS] {
        for skip in &self.skips {
            // The widest possible run has 127 stars because each uses two
            // pattern bytes. Its largest power-of-two skip is 64.
            if skip.distance == 64 {
                for word in (1..WORDS).rev() {
                    states[word] |= states[word - 1] & skip.mask[word - 1];
                }
            } else {
                let mut carry = 0;
                for (word, active) in states.iter_mut().enumerate() {
                    let reachable = *active & skip.mask[word];
                    *active |= (reachable << skip.distance) | carry;
                    carry = reachable >> (64 - skip.distance);
                }
            }
        }
        states
    }

    fn is_match(&self, line: &[u8], virtual_eof: bool, regex: &Regex) -> bool {
        let mut states = [0; WORDS];
        let mut previous_word = false;
        for (index, &byte) in line.iter().enumerate() {
            if (!regex.line_start || index == 0) && (!regex.word_start || !previous_word) {
                self.start(&mut states);
            }
            if states[self.accept_word] & self.accept_bit != 0 {
                let end_ok = match regex.end {
                    End::Anywhere => true,
                    End::CarriageReturn => byte == b'\r',
                    End::Word => !word(byte),
                };
                if end_ok {
                    return true;
                }
            }
            let mut carry = 0;
            let matches = &self.byte_masks[usize::from(byte)];
            for index in 0..WORDS {
                let taken = states[index] & matches[index];
                // After matching `a*`, stay on that term so another a can match.
                // For a plain `a`, move to the next bit, even if that means crossing
                // into the next 64-bit word.
                let advanced = taken & !self.repeated[index];
                states[index] = (taken & self.repeated[index]) | (advanced << 1) | carry;
                carry = advanced >> 63;
            }
            if regex.line_start && states.iter().all(|&state| state == 0) {
                return false;
            }
            states = self.close(states);
            if regex.word_start {
                previous_word = word(byte);
            }
        }
        if regex.end == End::CarriageReturn || (regex.end == End::Word && !virtual_eof) {
            return false;
        }
        if (!regex.line_start || line.is_empty())
            && (!regex.word_start || !previous_word)
            && (!regex.standalone_word_end || (regex.line_start && line.is_empty()))
        {
            self.start(&mut states);
        }
        if virtual_eof {
            states
                .iter()
                .zip(self.eof)
                .any(|(&state, allowed)| state & allowed != 0)
        } else {
            states[self.accept_word] & self.accept_bit != 0
        }
    }

    fn start(&self, states: &mut [u64; WORDS]) {
        for (state, initial) in states.iter_mut().zip(self.initial) {
            *state |= initial;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::findstr::pattern::parse;

    // Compare the new matcher with the old reverse scan. They must agree
    // even when an anchor consumes no input or the file ends without a newline.
    fn scalar(terms: &[Term], line: &[u8], start: bool, end: bool, virtual_eof: bool) -> bool {
        let len = line.len();
        let mut next: Vec<_> = (0..=len)
            .map(|position| !end || line.get(position) == Some(&b'\r'))
            .collect();
        let mut current = vec![false; len + 1];
        for term in terms.iter().rev() {
            for position in (0..=len).rev() {
                let advance = term.atom.advance(line, position, virtual_eof);
                current[position] = if term.repeated {
                    next[position]
                        || advance.is_some_and(|index| index > position && current[index])
                } else {
                    advance.is_some_and(|index| next[index])
                };
            }
            std::mem::swap(&mut next, &mut current);
        }
        if start {
            next[0]
        } else if matches!(terms.first().map(|term| &term.atom), Some(Atom::WordEnd)) {
            next[..len].iter().any(|&position| position)
        } else {
            next.iter().any(|&position| position)
        }
    }

    fn check(pattern: &[u8], lines: &[Vec<u8>]) {
        for ignore_case in [false, true] {
            let Some(terms) = parse(pattern, ignore_case).ok().flatten() else {
                return;
            };
            for start in [false, true] {
                for end in [false, true] {
                    let compiled = Regex::new(&terms, start, end);
                    for line in lines {
                        for virtual_eof in [false, true] {
                            assert_eq!(
                                compiled.is_match(line, virtual_eof),
                                scalar(&terms, line, start, end, virtual_eof),
                                "pattern={pattern:?}, line={line:?}, start={start}, end={end}, virtual_eof={virtual_eof}, ignore_case={ignore_case}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn bit_parallel_regex_matches_scalar_oracle() {
        let mut lines = vec![vec![], vec![b'\r'], vec![b'!'], vec![0x90]];
        for length in [1, 2, 6, 63, 64, 65, 127, 128, 129, 255] {
            lines.push(vec![b'a'; length]);
            let mut line = vec![b'a'; length];
            line.extend_from_slice(b"b\ra!");
            lines.push(line);
        }
        let mut random = 452u32;
        let mut next = |count| {
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            (random >> 24) as usize % count
        };
        let alphabet = b"Abbc!_\0\r\x82\x90";
        for _ in 0..24 {
            let length = next(40);
            lines.push(
                (0..length)
                    .map(|_| alphabet[next(alphabet.len())])
                    .collect(),
            );
        }

        let starts = [b"".as_slice(), b"^", br"\<", br"\<*"];
        let ends = [b"".as_slice(), b"$", br"\>"];
        let atoms = [
            b"a".as_slice(),
            b"b",
            b".",
            b"[a-c]",
            b"[^a]",
            br"\.",
            b"\x90",
        ];
        for index in 0..160 {
            let mut pattern = starts[next(starts.len())].to_vec();
            let count = if index % 3 == 0 { next(70) } else { next(8) };
            for _ in 0..count {
                pattern.extend_from_slice(atoms[next(atoms.len())]);
                if next(3) == 0 {
                    pattern.push(b'*');
                }
            }
            pattern.extend_from_slice(ends[next(ends.len())]);
            check(&pattern, &lines);
        }
        for count in [63, 64, 65, 127] {
            let mut pattern = b"a*".repeat(count);
            pattern.extend_from_slice(b"b");
            check(&pattern, &lines);
            check(&b".".repeat((count + 130).min(254)), &lines);
        }
    }
}
