//! Borrowed raw tokens and decoded argument words.

use std::borrow::Cow;

#[derive(Default)]
pub(crate) enum QuoteState {
    #[default]
    Unquoted,
    Quoted,
}

impl QuoteState {
    pub(crate) fn is_unquoted(&self) -> bool {
        matches!(self, Self::Unquoted)
    }

    pub(crate) fn toggle(&mut self) {
        *self = match self {
            Self::Unquoted => Self::Quoted,
            Self::Quoted => Self::Unquoted,
        };
    }
}

pub(super) fn command_text(source: &str) -> &str {
    source.trim_start().trim_start_matches('@').trim_start()
}

/// Late expansion has run, but quotes and caret escapes still belong to
/// the command's grammar. Decoding is an explicit, one-way choice.
#[derive(Clone, Copy)]
pub(crate) struct ArgumentTail<'a>(&'a str);

impl<'a> ArgumentTail<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        Self(source)
    }
    pub(crate) fn source(self) -> &'a str {
        self.0
    }
    pub(crate) fn words(self) -> impl Iterator<Item = RawWord<'a>> {
        raw_argument_words(self.0)
    }
    pub(crate) fn decoded(self) -> Vec<String> {
        decode_argument_words(self.0)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RawWord<'a>(&'a str);

impl<'a> RawWord<'a> {
    pub(crate) fn source(self) -> &'a str {
        self.0
    }
    pub(crate) fn decode(self) -> String {
        decode_operand(self.0)
    }
}

pub fn decode_argument_words(input: &str) -> Vec<String> {
    raw_argument_words(input).map(RawWord::decode).collect()
}

pub fn decode_command_name(head: &str) -> Cow<'_, str> {
    if !head.contains(['"', '^']) {
        return Cow::Borrowed(head);
    }
    Cow::Owned(
        decode_argument_words(head)
            .into_iter()
            .next()
            .unwrap_or_default(),
    )
}

/// Split the raw head using quote-aware whitespace. Carets stay in the source.
pub fn split_first_raw_word(input: &str) -> (&str, &str) {
    let input = input.trim_start();
    let (head, tail) = split_raw(input, char::is_whitespace, false);
    (head, tail.trim_start())
}

/// Iterate over the source of each decoded argument, including quotes and carets.
pub(crate) fn raw_argument_words(mut input: &str) -> impl Iterator<Item = RawWord<'_>> {
    std::iter::from_fn(move || {
        input = input.trim_start();
        if input.is_empty() {
            return None;
        }
        let (head, tail) = split_raw(input, char::is_whitespace, true);
        input = tail;
        Some(RawWord(head))
    })
}

pub(crate) fn split_batch_word(input: &str) -> (&str, &str) {
    split_raw(
        input.trim_start_matches(is_batch_delimiter),
        is_batch_delimiter,
        false,
    )
}

pub(super) fn split_caret_escaped_batch_word(input: &str) -> (&str, &str) {
    let (head, tail) = split_raw(
        input.trim_start_matches(is_batch_delimiter),
        is_batch_delimiter,
        true,
    );
    (head, tail.trim_start_matches(is_batch_delimiter))
}

pub(crate) fn is_batch_delimiter(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | ',' | ';' | '=')
}

fn split_raw(input: &str, delimiter: impl Fn(char) -> bool, escape_carets: bool) -> (&str, &str) {
    let mut quotes = QuoteState::default();
    let mut chars = input.char_indices();
    while let Some((index, ch)) = chars.next() {
        match ch {
            '^' if escape_carets && quotes.is_unquoted() => {
                chars.next();
            }
            '"' => quotes.toggle(),
            _ if quotes.is_unquoted() && delimiter(ch) => return input.split_at(index),
            _ => {}
        }
    }
    (input, "")
}

pub(crate) fn strip_outer_quotes(input: &str) -> &str {
    input
        .trim_end()
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(input)
}

pub fn consume_leading_word<'a>(input: &'a str, expected: &str) -> (bool, &'a str) {
    let (word, tail) = split_first_raw_word(input);
    if word.eq_ignore_ascii_case(expected) {
        (true, tail)
    } else {
        (false, input)
    }
}

pub(super) fn starts_with_help_switch(tail: &str) -> bool {
    tail.strip_prefix("/?").is_some_and(|rest| {
        rest.is_empty() || rest.starts_with(|ch: char| ch.is_whitespace() || "<>&|".contains(ch))
    })
}

/// Decode carets for a raw command tail. Native Windows argument forwarding
/// still needs its original double quotes.
pub(crate) fn unescape_carets(input: &str) -> Cow<'_, str> {
    if !input.contains('^') {
        return Cow::Borrowed(input);
    }
    Cow::Owned(decode(input, true))
}

/// Decode a single operand after its boundaries have already been found.
pub(crate) fn decode_operand(input: &str) -> String {
    decode(input, false)
}

fn decode(input: &str, keep_quotes: bool) -> String {
    let mut result = String::with_capacity(input.len());
    let mut quotes = QuoteState::default();
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                quotes.toggle();
                if keep_quotes {
                    result.push(ch);
                }
            }
            '^' if quotes.is_unquoted() => result.push(chars.next().unwrap_or('^')),
            _ => result.push(ch),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_views_keep_their_quoting_contracts() {
        let tail = ArgumentTail::new(r#"a^ b "" "x^ y" z^"#);
        assert_eq!(
            tail.words().map(RawWord::source).collect::<Vec<_>>(),
            ["a^ b", r#""""#, r#""x^ y""#, "z^"]
        );
        assert_eq!(tail.decoded(), ["a b", "", "x^ y", "z^"]);
        assert_eq!(split_first_raw_word(" a^ b c"), ("a^", "b c"));
        assert_eq!(
            decode_argument_words(" a^ b \"c d\" \"\""),
            ["a b", "c d", ""]
        );
        assert_eq!(unescape_carets("a^ b \"c^ d\""), "a b \"c^ d\"");
        assert_eq!(decode_operand("\"a ^ b\"^ c"), "a ^ b c");
    }
}
