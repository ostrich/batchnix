//! Identify slash boundaries before decoding arguments. Switch validity
//! belongs to the command. A bad switch must never become a file operand.

use std::io;

use super::options::{is_switch, native_path};
use crate::syntax::{ArgumentTail, decode_command_name, decode_operand};

/// A slash inside quotes or escaped by a caret is data. A command may
/// also stop scanning at a value such as XCOPY's /EXCLUDE:/tmp/list.
pub(super) fn next_slash(word: &str) -> Option<usize> {
    let mut quoted = false;
    let mut chars = word.strip_prefix('/')?.char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '"' => quoted = !quoted,
            '^' if !quoted => {
                chars.next();
            }
            '/' if !quoted => return Some(i + 1),
            _ => {}
        }
    }
    None
}

pub(super) fn joined(word: &str) -> bool {
    next_slash(word).is_some() && !native_path(word)
}

#[derive(Debug, PartialEq)]
pub(super) enum Argument<'a> {
    Operand(&'a str),
    Switch(&'a str),
}

impl Argument<'_> {
    pub(super) fn decode(&self) -> String {
        match self {
            Self::Operand(raw) | Self::Switch(raw) => decode_operand(raw),
        }
    }
}

pub(super) fn required(tail: ArgumentTail<'_>) -> io::Result<impl Iterator<Item = Argument<'_>>> {
    if tail.source().trim().is_empty() {
        return Err(io::Error::other("The syntax of the command is incorrect."));
    }
    Ok(scan(tail))
}

pub(super) fn scan(tail: ArgumentTail<'_>) -> impl Iterator<Item = Argument<'_>> {
    scan_with(tail, |_| false)
}

pub(super) fn scan_with(
    tail: ArgumentTail<'_>,
    takes_rest: fn(&str) -> bool,
) -> impl Iterator<Item = Argument<'_>> {
    tail.words()
        .flat_map(move |word| parts(word.source(), takes_rest))
}

/// Decide whether the *whole* word is a path once. After /Q starts a
/// switch list, even /tmp in /Q/tmp is a switch, never a deletion target.
fn parts(word: &str, takes_rest: fn(&str) -> bool) -> impl Iterator<Item = Argument<'_>> {
    // Quoting a complete argument (e.g. "/L") does not turn a switch
    // into a filename. Retain its raw spelling for the command parser.
    let switches = is_switch(&decode_command_name(word));
    let mut rest = word;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        if !switches {
            return Some(Argument::Operand(std::mem::take(&mut rest)));
        }
        // In /Q//F the second slash is the offending switch name.
        // Keep both slashes for the diagnostic and stop at the error.
        if rest.starts_with("//") {
            return Some(Argument::Switch(&std::mem::take(&mut rest)[..2]));
        }
        let end = if takes_rest(rest) {
            rest.len()
        } else {
            next_slash(rest).unwrap_or(rest.len())
        };
        let (part, next) = rest.split_at(end);
        rest = next;
        Some(Argument::Switch(part))
    })
}

#[cfg(test)]
mod tests {
    use super::{Argument::*, *};

    #[test]
    fn switch_boundaries_respect_quotes_escapes_and_utf8() {
        let args = ArgumentTail::new(r#"/Q/"a/b"/é^/x/O:zz "/L" src/a "src/a b""#);
        assert_eq!(
            scan(args).collect::<Vec<_>>(),
            [
                Switch("/Q"),
                Switch(r#"/"a/b""#),
                Switch("/é^/x"),
                Switch("/O:zz"),
                Switch(r#""/L""#),
                Operand("src/a"),
                Operand(r#""src/a b""#)
            ]
        );
    }

    #[test]
    fn malformed_suffixes_remain_switches() {
        let args = ArgumentTail::new("/Q/tmp//bad /bad/");
        assert_eq!(
            scan(args).collect::<Vec<_>>(),
            [
                Switch("/Q"),
                Switch("/tmp"),
                Switch("//"),
                Switch("/bad"),
                Switch("/")
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn native_destinations_need_not_exist() {
        for path in ["/tmp/new/a", r#""/tmp/a b/q""#, r#"/"tmp"/new/q"#] {
            assert_eq!(
                scan(ArgumentTail::new(path)).collect::<Vec<_>>(),
                [Operand(path)]
            );
        }
    }
}
