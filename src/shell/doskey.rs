//! DOSKEY expands a line once, before the interactive shell parses it.

use std::collections::{BTreeMap, VecDeque};

#[derive(Clone)]
pub(crate) struct Doskey {
    pub(crate) macros: BTreeMap<String, (String, String)>,
    pub(crate) history: VecDeque<String>,
    pub(crate) limit: usize,
    pub(crate) reset: bool,
}

impl Default for Doskey {
    fn default() -> Self {
        Self {
            macros: BTreeMap::new(),
            history: VecDeque::new(),
            limit: 50,
            reset: true,
        }
    }
}

impl Doskey {
    pub(crate) fn resize(&mut self, limit: usize) {
        self.limit = limit;
        self.history
            .drain(..self.history.len().saturating_sub(limit));
        self.reset = true;
    }

    pub(crate) fn clear(&mut self) {
        self.history.clear();
        self.reset = true;
    }

    pub(crate) fn define(&mut self, text: &str) -> bool {
        let Some((name, value)) = text.split_once('=') else {
            return false;
        };
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return false;
        }
        let key = name.to_lowercase();
        if value.is_empty() {
            self.macros.remove(&key);
        } else {
            self.macros.insert(key, (name.into(), value.into()));
        }
        true
    }

    pub(crate) fn enter(&mut self, line: &str) -> Vec<String> {
        if self.limit > 0 {
            if self.history.len() >= self.limit {
                self.history.pop_front();
            }
            self.history.push_back(line.into());
        }
        let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let Some((_, body)) = self.macros.get(&name.to_lowercase()) else {
            return vec![line.into()];
        };
        let args: Vec<_> = crate::syntax::raw_argument_words(rest)
            .take(9)
            .map(|w| w.source())
            .collect();
        let mut result = Vec::new();
        let mut command = String::new();
        let mut chars = body.chars();
        while let Some(c) = chars.next() {
            if c != '$' {
                command.push(c);
                continue;
            }
            match chars.next() {
                Some('t' | 'T') => result.push(std::mem::take(&mut command)),
                Some('g' | 'G') => command.push('>'),
                Some('l' | 'L') => command.push('<'),
                Some('b' | 'B') => command.push('|'),
                Some('$') | None => command.push('$'),
                Some('*') => command.push_str(rest.trim_start()),
                Some(n @ '1'..='9') => {
                    command.push_str(args.get(n as usize - '1' as usize).unwrap_or(&""))
                }
                Some(c) => {
                    command.push('$');
                    command.push(c);
                }
            }
        }
        result.push(command);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expand_prompt_once_and_remember_original() {
        let mut d = Doskey::default();
        d.define("Say=echo $2 $1$Tsay $* $B more $Glog $$");
        assert_eq!(
            d.enter("say \"a b\" c"),
            ["echo c \"a b\"", "say \"a b\" c | more >log $"]
        );
        assert_eq!(d.enter(" say"), [" say"]);
        d.resize(1);
        assert_eq!(d.history, [" say"]);
        d.define("say=");
        assert_eq!(d.enter("Say"), ["Say"]);
    }
}
