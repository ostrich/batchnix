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

/// The text after the command name, with variables already expanded.
/// Keep quotes and carets until the command decides how to read them.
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

/// Split at the first whitespace outside quotes. Leave carets untouched.
pub fn split_first_raw_word(input: &str) -> (&str, &str) {
    let input = input.trim_start();
    let (head, tail) = split_raw(input, char::is_whitespace, false);
    (head, tail.trim_start())
}

/// Yield each argument exactly as written, including quotes and carets.
pub(crate) fn raw_argument_words(input: &str) -> impl Iterator<Item = RawWord<'_>> {
    words(input, char::is_whitespace)
}

/// Plain FOR lists also use batch delimiters. FOR /F has its own input grammar.
pub(crate) fn for_words(input: &str) -> impl Iterator<Item = RawWord<'_>> {
    words(input, |ch| ch.is_whitespace() || is_batch_delimiter(ch))
}

fn words(mut input: &str, delimiter: impl Fn(char) -> bool) -> impl Iterator<Item = RawWord<'_>> {
    std::iter::from_fn(move || {
        input = input.trim_start_matches(&delimiter);
        if input.is_empty() {
            return None;
        }
        let (head, tail) = split_raw(input, &delimiter, true);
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

/// A command can give punctuation meaning only in particular contexts.
/// Keep the raw byte offset so callers can also return slices of the source.
pub(crate) enum ArgumentChar {
    Quote,
    Quoted(char),
    Escaped(char),
    Plain(char),
}

pub(crate) fn argument_chars(
    input: &str,
    escape_carets: bool,
) -> impl Iterator<Item = (usize, ArgumentChar)> {
    let mut quotes = QuoteState::default();
    let mut chars = input.char_indices();
    std::iter::from_fn(move || {
        let (index, ch) = chars.next()?;
        let item = match ch {
            '"' => {
                quotes.toggle();
                ArgumentChar::Quote
            }
            _ if !quotes.is_unquoted() => ArgumentChar::Quoted(ch),
            '^' if escape_carets => ArgumentChar::Escaped(chars.next().map_or('^', |(_, c)| c)),
            _ => ArgumentChar::Plain(ch),
        };
        Some((index, item))
    })
}

fn split_raw(input: &str, delimiter: impl Fn(char) -> bool, escape_carets: bool) -> (&str, &str) {
    for (index, item) in argument_chars(input, escape_carets) {
        if matches!(item, ArgumentChar::Plain(ch) if delimiter(ch)) {
            return input.split_at(index);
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
    for (_, item) in argument_chars(input, true) {
        match item {
            ArgumentChar::Quote if keep_quotes => result.push('"'),
            ArgumentChar::Quote => {}
            ArgumentChar::Plain(ch) | ArgumentChar::Quoted(ch) | ArgumentChar::Escaped(ch) => {
                result.push(ch)
            }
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
