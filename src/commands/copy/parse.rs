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
            match arg.to_ascii_uppercase().as_str() {
                "/A" | "/B" => {
                    let selected = if arg.eq_ignore_ascii_case("/A") {
                        TransferMode::Ascii
                    } else {
                        TransferMode::Binary
                    };
                    if let Some(destination_operand) = &mut request.destination {
                        destination_operand.mode = Some(selected);
                    } else {
                        mode = Some(selected);
                        if let Some(source) = request.sources.last_mut() {
                            source.mode = mode;
                        }
                    }
                }
                "/Y" => request.options.overwrite = true,
                "/-Y" => request.options.overwrite = false,
                "/V" => request.options.verify = true,
                "/L" => request.options.preserve_link = true,
                "/D" if cfg!(windows) => request.options.decrypt = true,
                "/N" if cfg!(windows) => request.options.use_short_names = true,
                "/D" | "/N" => {
                    return Err(io::Error::other(format!(
                        "COPY {arg} is unavailable on this host"
                    )));
                }
                "/Z" => {
                    request.options.restartable = true;
                    if !cfg!(windows) && argument_tail.contains("\\\\") {
                        return Err(io::Error::other(
                            "Restartable COPY of network files is unavailable",
                        ));
                    }
                }
                _ if is_switch(&arg) => {
                    return Err(io::Error::other(format!("Unsupported COPY option: {arg}")));
                }
                _ if arg.is_empty() => return Err(invalid_syntax()),
                _ => match position {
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

pub(in crate::commands) fn switch_name(value: &str) -> bool {
    ["A", "B", "D", "L", "N", "V", "Y", "-Y", "Z"]
        .iter()
        .any(|name| name.eq_ignore_ascii_case(value))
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
        if !switch_name(&text[start + 1..end]) {
            break;
        }
        split = Some(index);
    }
    if let Some(index) = split {
        let start = switches[index];
        let prefix = &text[..start];
        // On Unix, keep absolute paths intact. In a relative path such as
        // `docs/a`, treat `/a` as part of the name if `docs` is a directory.
        let native_path = crate::commands::compact::native_prefix(&text)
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
