//! CHOICE options, prompt, and selection.

use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

use super::options::require_operand;
use crate::io::Streams;
use crate::io::terminal::key;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::decode_argument_words;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let Options {
        keys,
        prompt,
        hide_choices,
        case_sensitive,
        default_choice,
        timeout_seconds,
    } = match parse(argument_tail) {
        Ok(options) => options,
        Err(error) => {
            for line in error.to_string().split('\n') {
                streams.write_stderr_line(line)?;
            }
            return shell.complete_with_status(255);
        }
    };
    let keys_equal = |a: char, b: char| {
        if case_sensitive {
            a == b
        } else {
            a.to_uppercase().eq(b.to_uppercase())
        }
    };
    let mut validated_keys = Vec::new();
    for ch in keys.chars() {
        if !(ch.is_ascii_alphanumeric() || ('\u{80}'..='\u{fe}').contains(&ch))
            || validated_keys
                .iter()
                .any(|&previous| keys_equal(ch, previous))
        {
            streams.write_stderr_line("ERROR: Invalid choice list.")?;
            return shell.complete_with_status(255);
        }
        validated_keys.push(ch);
    }
    let default_index =
        default_choice.and_then(|ch| validated_keys.iter().position(|&key| keys_equal(ch, key)));
    if validated_keys.is_empty() || default_choice.is_some() && default_index.is_none() {
        streams.write_stderr_line(
            "ERROR: Invalid syntax. Default choice is not found in the specified choices.",
        )?;
        streams.write_stderr_line("Type \"CHOICE /?\" for usage.")?;
        return shell.complete_with_status(255);
    }
    if !prompt.is_empty() {
        streams.stdout_mut().write_all(prompt.as_bytes())?;
        streams.stdout_mut().write_all(b" ")?;
    }
    if !hide_choices {
        let display = validated_keys
            .iter()
            .map(char::to_string)
            .collect::<Vec<_>>()
            .join(",");
        write!(streams.stdout_mut(), "[{display}]?")?;
    }
    streams.stdout_mut().flush()?;
    let start = Instant::now();
    loop {
        let wait = timeout_seconds
            .map(Duration::from_secs)
            .map(|duration| duration.saturating_sub(start.elapsed()));
        let pressed = if wait.is_some_and(|time| time.is_zero()) {
            None
        } else {
            key(streams, wait)?
        };
        let index = match pressed {
            Some('\x03') => return shell.complete_with_status(0),
            Some(ch) => match validated_keys.iter().position(|&key| keys_equal(ch, key)) {
                Some(index) => index,
                None => {
                    if streams.stdout().is_terminal() {
                        streams.stdout_mut().write_all(b"\x07")?;
                    }
                    continue;
                }
            },
            None => match default_index {
                Some(index) => index,
                None => {
                    streams.write_stderr_line("ERROR: No choice was read.")?;
                    return shell.complete_with_status(255);
                }
            },
        };
        streams.write_stdout_line(&validated_keys[index].to_string())?;
        return shell.complete_with_status((index + 1) as i32);
    }
}

struct Options {
    keys: String,
    prompt: String,
    hide_choices: bool,
    case_sensitive: bool,
    default_choice: Option<char>,
    timeout_seconds: Option<u64>,
}

fn parse(argument_tail: &str) -> io::Result<Options> {
    let mut keys = "YN".to_owned();
    let mut prompt = String::new();
    let mut hide_choices = false;
    let mut case_sensitive = false;
    let mut default_choice = None;
    let mut timeout_seconds = None;
    let mut args = decode_argument_words(argument_tail).into_iter();
    while let Some(arg) = args.next() {
        match arg.to_ascii_uppercase().as_str() {
            "/C" => keys = require_operand(&mut args, "/C")?,
            "/M" => prompt = require_operand(&mut args, "/M")?,
            "/N" => hide_choices = true,
            "/CS" => case_sensitive = true,
            "/T" => {
                let value = require_operand(&mut args, "/T")?;
                timeout_seconds = Some(
                    value
                        .parse::<u64>()
                        .ok()
                        .filter(|n| *n <= 9999)
                        .ok_or_else(|| io::Error::other("Invalid CHOICE timeout"))?,
                );
            }
            "/D" => {
                let value = require_operand(&mut args, "/D")?;
                let mut chars = value.chars();
                default_choice = Some(
                    chars
                        .next()
                        .filter(|_| chars.next().is_none())
                        .ok_or_else(|| io::Error::other("Invalid default choice"))?,
                );
            }
            _ => {
                return Err(io::Error::other(format!(
                    "ERROR: Invalid argument/option - '{arg}'.\nType \"CHOICE /?\" for usage."
                )));
            }
        }
    }
    if default_choice.is_some() != timeout_seconds.is_some() {
        return Err(io::Error::other("CHOICE /T and /D must be used together"));
    }
    Ok(Options {
        keys,
        prompt,
        hide_choices,
        case_sensitive,
        default_choice,
        timeout_seconds,
    })
}
