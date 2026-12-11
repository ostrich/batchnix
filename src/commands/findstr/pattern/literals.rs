//! Shared search for an unanchored list of literal byte patterns.

use std::collections::VecDeque;

use memchr::{memchr, memchr2, memchr3};

pub(super) struct Literals {
    root: Box<[usize; 256]>,
    starters: Vec<u8>,
    states: Vec<State>,
}

#[derive(Default)]
struct State {
    edges: Vec<(u8, usize)>,
    fallback: usize,
    accepts: bool,
}

impl State {
    fn edge(&self, byte: u8) -> Result<usize, usize> {
        self.edges.binary_search_by_key(&byte, |&(value, _)| value)
    }

    fn next(&self, byte: u8) -> Option<usize> {
        self.edge(byte).ok().map(|index| self.edges[index].1)
    }
}

impl Literals {
    pub(super) fn new(needles: impl Iterator<Item = impl AsRef<[u8]>>) -> Self {
        let mut states = vec![State::default()];
        for needle in needles {
            let mut node = 0;
            for &byte in needle.as_ref() {
                let state = &mut states[node];
                node = match state.edge(byte) {
                    Ok(edge) => state.edges[edge].1,
                    Err(edge) => {
                        let child = states.len();
                        states[node].edges.insert(edge, (byte, child));
                        states.push(State::default());
                        child
                    }
                };
            }
            states[node].accepts = true;
        }
        let mut root = Box::new([0; 256]);
        let mut starters = Vec::new();
        let mut parents = VecDeque::new();
        for &(byte, child) in &states[0].edges {
            root[usize::from(byte)] = child;
            starters.push(byte);
            parents.push_back(child);
        }
        let mut set = Self {
            root,
            starters,
            states,
        };
        while let Some(parent) = parents.pop_front() {
            for edge in 0..set.states[parent].edges.len() {
                let (byte, child) = set.states[parent].edges[edge];
                let fallback = set.step(set.states[parent].fallback, byte);
                set.states[child].fallback = fallback;
                set.states[child].accepts |= set.states[fallback].accepts;
                parents.push_back(child);
            }
        }
        set
    }

    fn step(&self, mut state: usize, byte: u8) -> usize {
        while state != 0 {
            if let Some(child) = self.states[state].next(byte) {
                return child;
            }
            state = self.states[state].fallback;
        }
        self.root[usize::from(byte)]
    }

    pub(super) fn is_match(&self, line: &[u8]) -> bool {
        if self.states[0].accepts {
            return true;
        }
        let mut state = 0;
        let mut cursor = 0;
        while cursor < line.len() {
            if state == 0 {
                // With at most three possible starting bytes, we can jump
                // to the next one. Otherwise, let `step` check this byte.
                let rest = &line[cursor..];
                let start = match self.starters.as_slice() {
                    [a] => memchr(*a, rest),
                    [a, b] => memchr2(*a, *b, rest),
                    [a, b, c] => memchr3(*a, *b, *c, rest),
                    _ => Some(0),
                };
                let Some(start) = start else { return false };
                cursor += start;
            }
            state = self.step(state, line[cursor]);
            if self.states[state].accepts {
                return true;
            }
            cursor += 1;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_matcher_follows_suffix_links_and_byte_boundaries() {
        let needles = [
            b"ababac".as_slice(),
            b"bac",
            b"abb",
            b"world",
            b"\0\xff",
            b"bb\0",
            b"aaaab",
            b"words",
            b"abcabc",
        ];
        let compiled = Literals::new(needles.iter());
        for line in [
            b"".as_slice(),
            b"ab",
            b"ababababac",
            b"ababab!",
            b"cbacw",
            b"ababcabc",
            b"aaaaaaaab",
            b"word",
            b"an otherwise empty line",
            b"b\0\xff",
            b"bbb\x00",
        ] {
            assert_eq!(
                compiled.is_match(line),
                needles
                    .iter()
                    .any(|needle| memchr::memmem::find(line, needle).is_some()),
                "{line:?}"
            );
        }
        assert!(Literals::new([b""].iter()).is_match(b""));
    }
}
