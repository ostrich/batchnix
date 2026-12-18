//! COPY joins, attached switches and positional transfer modes.

use std::io;

use super::{Operand, Options, Request, TransferMode};
use crate::commands::options::is_switch;
use crate::shell::Shell;
use crate::syntax::{ArgumentChar, argument_chars};

#[derive(PartialEq, Eq)]
enum OperandPosition {
    Source,
    JoinOrDestination,
    Done,
}

impl Request {
    pub(super) fn parse(shell: &Shell, argument_tail: &str) -> io::Result<Self> {
        let mut request = Self {
            sources: Vec::new(),
            destination: None,
            concatenate_sources: false,
            options: Options {
                overwrite: shell.in_batch(),
                verify: shell.verify,
                ..Options::default()
            },
        };
        let defaults = shell.env.get("COPYCMD").map_or("", String::as_str);
        let mut mode = None;
        let mut position = OperandPosition::Source;
        for token in tokenize_operands(shell, defaults)
            .into_iter()
            .chain(tokenize_operands(shell, argument_tail))
        {
            match token {
                Token::Invalid => return Err(invalid_syntax()),
                Token::Join => {
                    if position != OperandPosition::JoinOrDestination {
                        return Err(invalid_syntax());
                    }
                    request.concatenate_sources = true;
                    position = OperandPosition::Source;
                }
                Token::Switch(Switch::Mode(selected)) => {
                    if let Some(destination_operand) = &mut request.destination {
                        destination_operand.mode = Some(selected);
                    } else {
                        mode = Some(selected);
                        if let Some(source) = request.sources.last_mut() {
                            source.mode = mode;
                        }
                    }
                }
                Token::Switch(Switch::Overwrite(value)) => request.options.overwrite = value,
                Token::Switch(Switch::Verify) => request.options.verify = true,
                Token::Switch(Switch::PreserveLink) => request.options.preserve_link = true,
                // Unix has neither EFS nor DOS aliases. Ordinary files
                // already have the name and plaintext contents to copy.
                Token::Switch(Switch::Decrypt) => request.options.decrypt = true,
                Token::Switch(Switch::ShortNames) => request.options.use_short_names = true,
                Token::Switch(Switch::Restartable) => {
                    request.options.restartable = true;
                    if !cfg!(windows) && argument_tail.contains("\\\\") {
                        return Err(io::Error::other(
                            "Restartable COPY of network files is unavailable",
                        ));
                    }
                }
                Token::Word(arg) if arg.is_empty() => return Err(invalid_syntax()),
                Token::Word(arg) => match position {
                    OperandPosition::Source => {
                        request.sources.push(Operand { name: arg, mode });
                        position = OperandPosition::JoinOrDestination;
                    }
                    OperandPosition::JoinOrDestination => {
                        request.destination = Some(Operand {
                            name: arg,
                            mode: None,
                        });
                        position = OperandPosition::Done;
                    }
                    OperandPosition::Done => return Err(invalid_syntax()),
                },
            }
        }
        if request.sources.is_empty() {
            return Err(invalid_syntax());
        }
        Ok(request)
    }
}

enum Token {
    Switch(Switch),
    Invalid,
    Word(String),
    Join,
}

fn tokenize_operands(shell: &Shell, argument_tail: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut switches = Vec::new();
    let mut present = false;
    for (_, item) in argument_chars(argument_tail, true) {
        match item {
            ArgumentChar::Quote => present = true,
            // COPY treats an unquoted plus as a join even after caret decoding.
            ArgumentChar::Plain('+') | ArgumentChar::Escaped('+') => {
                finish_word(shell, &mut tokens, &mut word, &mut switches, &mut present);
                tokens.push(Token::Join);
            }
            ArgumentChar::Plain(ch) if ch.is_whitespace() => {
                finish_word(shell, &mut tokens, &mut word, &mut switches, &mut present);
            }
            ArgumentChar::Plain(ch) | ArgumentChar::Quoted(ch) | ArgumentChar::Escaped(ch) => {
                if matches!(item, ArgumentChar::Plain('/')) {
                    // Remember where the unquoted slashes are. Once we have the
                    // whole word, we can tell an attached switch like `file/B`
                    // from a slash in a Unix path.
                    switches.push(word.len());
                }
                word.push(ch);
                present = true;
            }
        }
    }
    finish_word(shell, &mut tokens, &mut word, &mut switches, &mut present);
    tokens
}

// COPY also accepts switches on operands such as file.txt/B. Use the
// same grammar to recognize those suffixes and to apply standalone flags.
enum Switch {
    Mode(TransferMode),
    Overwrite(bool),
    Verify,
    PreserveLink,
    Decrypt,
    ShortNames,
    Restartable,
}

impl Switch {
    // See copy_compact_modes_use_the_first_letter_and_keep_slash_boundaries.
    // CMD uses the first mode in a run like /BZZ. /Y and /-Y have
    // to stand alone. Only accept tails made of known switches, so a
    // misspelling such as /nope cannot accidentally authorize a copy.
    fn standalone(word: &str) -> Option<Self> {
        if let Some(flag) = Self::parse(word) {
            return Some(flag);
        }
        let (first, mut rest) = word.split_at_checked(2)?;
        let flag = Self::parse(first)?;
        if matches!(flag, Self::Overwrite(_)) {
            return None;
        }
        while !rest.is_empty() {
            let (next, tail) = rest.split_at_checked(if rest.starts_with('-') { 2 } else { 1 })?;
            Self::letter(next)?;
            rest = tail;
        }
        Some(flag)
    }

    fn parse(word: &str) -> Option<Self> {
        Self::letter(word.strip_prefix('/')?)
    }

    fn letter(name: &str) -> Option<Self> {
        let flag = match name.as_bytes() {
            [flag] => flag.to_ascii_uppercase(),
            [b'-', b'y' | b'Y'] => return Some(Self::Overwrite(false)),
            _ => return None,
        };
        Some(match flag {
            b'A' => Self::Mode(TransferMode::Ascii),
            b'B' => Self::Mode(TransferMode::Binary),
            b'Y' => Self::Overwrite(true),
            b'V' => Self::Verify,
            b'L' => Self::PreserveLink,
            b'D' => Self::Decrypt,
            b'N' => Self::ShortNames,
            b'Z' => Self::Restartable,
            _ => return None,
        })
    }
}

fn finish_word(
    shell: &Shell,
    tokens: &mut Vec<Token>,
    word: &mut String,
    switches: &mut Vec<usize>,
    present: &mut bool,
) {
    if !std::mem::take(present) {
        return;
    }
    let text = std::mem::take(word);
    // Treat a slash-led group atomically. In particular a malformed
    // suffix must not fall through to the attached filename grammar.
    if text.starts_with('/') {
        if !is_switch(&text) {
            tokens.push(Token::Word(text));
        } else if switches.first() == Some(&0) {
            switches.push(text.len());
            for pair in switches.windows(2) {
                let part = &text[pair[0]..pair[1]];
                tokens.push(Switch::standalone(part).map_or(Token::Invalid, Token::Switch));
            }
        } else {
            // A fully quoted "/Y" still names a switch.
            tokens.push(Switch::parse(&text).map_or(Token::Invalid, Token::Switch));
        }
        switches.clear();
        return;
    }
    let mut split = None;
    for (index, &start) in switches.iter().enumerate().rev() {
        let end = switches.get(index + 1).copied().unwrap_or(text.len());
        if Switch::parse(&text[start..end]).is_none() {
            break;
        }
        split = Some(index);
    }
    if let Some(index) = split {
        let start = switches[index];
        let prefix = &text[..start];
        // In a relative Unix path like docs/a, keep /a as part of
        // the filename if docs is a directory.
        let native_path = cfg!(unix)
            && shell
                .paths
                .resolve_path(prefix)
                .is_ok_and(|path| path.is_dir());
        if !native_path {
            tokens.push(Token::Word(prefix.to_owned()));
            for (index, &start) in switches.iter().enumerate().skip(index) {
                let end = switches.get(index + 1).copied().unwrap_or(text.len());
                tokens.push(Token::Switch(Switch::parse(&text[start..end]).unwrap()));
            }
            switches.clear();
            return;
        }
    }
    tokens.push(Token::Word(text));
    switches.clear();
}

fn invalid_syntax() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "The syntax of the command is incorrect.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_distinguishes_quoted_and_escaped_punctuation() {
        let shell = Shell::new().unwrap();
        let tokens = tokenize_operands(&shell, r#""a+b"/B^+é^/A "out file""#);
        assert!(matches!(
            tokens.as_slice(),
            [
                Token::Word(first),
                Token::Switch(Switch::Mode(TransferMode::Binary)),
                Token::Join,
                Token::Word(second),
                Token::Word(destination),
            ] if first == "a+b" && second == "é/A" && destination == "out file"
        ));
    }
}
