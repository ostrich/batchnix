//! COPY joins, attached switches and positional transfer modes.

use std::io;

use super::{Operand, Options, Request, TransferMode};
use crate::commands::options::is_switch;
use crate::shell::Shell;
use crate::syntax::QuoteState;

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
            let Token::Word(arg) = token else {
                if position != OperandPosition::JoinOrDestination {
                    return Err(invalid_syntax());
                }
                request.concatenate_sources = true;
                position = OperandPosition::Source;
                continue;
            };
            match Switch::parse(&arg) {
                Some(Switch::Mode(selected)) => {
                    if let Some(destination_operand) = &mut request.destination {
                        destination_operand.mode = Some(selected);
                    } else {
                        mode = Some(selected);
                        if let Some(source) = request.sources.last_mut() {
                            source.mode = mode;
                        }
                    }
                }
                Some(Switch::Overwrite(value)) => request.options.overwrite = value,
                Some(Switch::Verify) => request.options.verify = true,
                Some(Switch::PreserveLink) => request.options.preserve_link = true,
                Some(Switch::Decrypt) if cfg!(windows) => request.options.decrypt = true,
                Some(Switch::ShortNames) if cfg!(windows) => request.options.use_short_names = true,
                Some(Switch::Decrypt | Switch::ShortNames) => {
                    return Err(io::Error::other(format!(
                        "COPY {arg} is unavailable on this host"
                    )));
                }
                Some(Switch::Restartable) => {
                    request.options.restartable = true;
                    if !cfg!(windows) && argument_tail.contains("\\\\") {
                        return Err(io::Error::other(
                            "Restartable COPY of network files is unavailable",
                        ));
                    }
                }
                None if is_switch(&arg) => {
                    return Err(io::Error::other(format!("Unsupported COPY option: {arg}")));
                }
                None if arg.is_empty() => return Err(invalid_syntax()),
                None => match position {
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
    Word(String),
    Join,
}

fn tokenize_operands(shell: &Shell, argument_tail: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut switches = Vec::new();
    let mut quotes = QuoteState::default();
    let mut present = false;
    let mut chars = argument_tail.chars();
    while let Some(ch) = chars.next() {
        let escaped = quotes.is_unquoted() && ch == '^';
        let ch = if escaped {
            chars.next().unwrap_or('^')
        } else {
            ch
        };
        match ch {
            '"' if !escaped => {
                quotes.toggle();
                present = true;
            }
            '+' if quotes.is_unquoted() => {
                finish_word(shell, &mut tokens, &mut word, &mut switches, &mut present);
                tokens.push(Token::Join);
            }
            c if quotes.is_unquoted() && !escaped && c.is_whitespace() => {
                finish_word(shell, &mut tokens, &mut word, &mut switches, &mut present);
            }
            ch => {
                if ch == '/' && quotes.is_unquoted() && !escaped {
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
    fn parse(word: &str) -> Option<Self> {
        let name = word.strip_prefix('/')?;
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
        // On Unix, keep absolute paths intact. In a relative path such as
        // `docs/a`, treat `/a` as part of the name if `docs` is a directory.
        let native_path = crate::commands::options::native_path(&text)
            || cfg!(unix)
                && start != 0
                && (text.starts_with('/')
                    || shell
                        .paths
                        .resolve_path(prefix)
                        .is_ok_and(|path| path.is_dir()));
        if !native_path {
            if start != 0 {
                tokens.push(Token::Word(prefix.to_owned()));
            }
            for (index, &start) in switches.iter().enumerate().skip(index) {
                let end = switches.get(index + 1).copied().unwrap_or(text.len());
                tokens.push(Token::Word(text[start..end].to_owned()));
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
