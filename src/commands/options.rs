//! Operand checks shared by commands with the same option rules.

use std::{io, path::Path};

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
    has_switch_shape(argument) && !Path::new(argument).exists()
}

// Other commands always treat slash-prefixed names as switches on Windows.
pub(super) fn is_switch(argument: &str) -> bool {
    has_switch_shape(argument) && (cfg!(windows) || !Path::new(argument).exists())
}

fn has_switch_shape(argument: &str) -> bool {
    argument.starts_with('/') && !argument[1..].contains('/')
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
