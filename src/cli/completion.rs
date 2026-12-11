//! Completion boundaries for unfinished, unexpanded input.

use std::borrow::Cow;

use crate::syntax::QuoteState;
use crate::syntax::decode_operand;

/// Return where to start replacing text, the decoded prefix to match,
/// and whether the word started with a quote. Measure the byte offset
/// in the original line because decoding can remove quotes and carets.
pub(crate) fn completion_word(line: &str) -> (usize, Cow<'_, str>, bool) {
    let mut start = 0;
    let mut quotes = QuoteState::default();
    let mut chars = line.char_indices();
    while let Some((index, ch)) = chars.next() {
        match ch {
            '"' => quotes.toggle(),
            '^' if quotes.is_unquoted() => {
                chars.next();
            }
            ch if quotes.is_unquoted()
                && (ch.is_whitespace() || matches!(ch, '&' | '|' | '<' | '>' | '(' | ')')) =>
            {
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    let raw = &line[start..];
    let word = if raw.contains(['"', '^']) {
        Cow::Owned(decode_operand(raw))
    } else {
        Cow::Borrowed(raw)
    };
    (start, word, raw.starts_with('"'))
}

pub(crate) fn completion_replacement(
    directory: &str,
    name: &str,
    suffix: &str,
    quoted: bool,
) -> String {
    let mut replacement = String::with_capacity(directory.len() + name.len() + suffix.len() + 2);
    if quoted {
        replacement.push('"');
    }
    for ch in directory.chars().chain(name.chars()).chain(suffix.chars()) {
        if !quoted && (ch.is_whitespace() || matches!(ch, '^' | '&' | '|' | '<' | '>' | '(' | ')'))
        {
            replacement.push('^');
        }
        replacement.push(ch);
    }
    // Leave a directory's quote open for further traversal.
    if quoted && suffix.is_empty() {
        replacement.push('"');
    }
    replacement
}
