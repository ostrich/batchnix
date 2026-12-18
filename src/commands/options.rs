//! Operand checks shared by commands with the same option rules.

use std::{io, path::Path};

/// Check the first component, not just the final file. A destination such
/// as /tmp/new/dir can be a native path before either directory exists.
pub(super) fn native_path(word: &str) -> bool {
    if !cfg!(unix) || !word.starts_with('/') {
        return false;
    }
    // A bare letter such as /Q or /L must keep its switch meaning.
    // A Unix file with that name can be addressed as /./Q or /./L.
    if matches!(word.as_bytes(), [b'/', letter] if letter.is_ascii_alphabetic()) {
        return false;
    }
    let end = word[1..].find('/').map_or(word.len(), |i| i + 1);
    Path::new(&word[..end]).symlink_metadata().is_ok()
}

pub(super) fn invalid_parameter(value: &str) -> io::Error {
    io::Error::other(format!("Parameter format not correct - \"{value}\"."))
}

pub(super) fn invalid_switch(value: &str, known: &str) -> io::Error {
    if value
        .as_bytes()
        .first()
        .is_some_and(|ch| known.as_bytes().contains(&ch.to_ascii_uppercase()))
    {
        invalid_parameter(value)
    } else {
        io::Error::other(format!("Invalid switch - \"{value}\"."))
    }
}

// DIR and DEL accept /A:R and /AR. When a value is malformed CMD
// quotes the unconsumed suffix, retaining the user's capitalization.
pub(super) fn switch_letters(value: &str, allowed: &str) -> io::Result<String> {
    let value = value.strip_prefix(':').unwrap_or(value);
    let upper = value.to_ascii_uppercase();
    if let Some(index) = upper.find(|c| !allowed.contains(c)) {
        return Err(invalid_parameter(&value[index..]));
    }
    Ok(upper)
}

pub(super) fn attribute_letters(value: &str) -> io::Result<String> {
    switch_letters(value, "DHRASLIOX-")
}

pub(super) fn require_operand(
    arguments: &mut impl Iterator<Item = String>,
    switch: &str,
) -> io::Result<String> {
    arguments
        .next()
        .ok_or_else(|| io::Error::other(format!("Missing operand for {switch}")))
}

// Some commands accept an existing slash-prefixed path on either host.
pub(super) fn is_switch_unless_existing_path(argument: &str) -> bool {
    is_switch(argument) && (!cfg!(windows) || !Path::new(argument).exists())
}

// Other commands always treat slash-prefixed names as switches on Windows.
pub(super) fn is_switch(argument: &str) -> bool {
    argument.starts_with('/') && !native_path(argument)
}

pub(super) fn operands(values: Vec<String>) -> io::Result<Vec<String>> {
    if values.is_empty() {
        return Err(io::Error::other("The syntax of the command is incorrect."));
    }
    Ok(values)
}

pub(super) enum ParseError {
    Io(io::Error),
    Usage(String),
}

impl From<io::Error> for ParseError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
