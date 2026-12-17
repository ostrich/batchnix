//! START argument syntax and command diagnostics.

use super::compact;

use crate::io::Streams;
use crate::platform::process::Priority;
use crate::shell::{ExecutionResult, Shell, StartRequest};
use crate::syntax::{decode_command_name, split_first_raw_word};

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let request = match parse(argument_tail) {
        Ok(request) => request,
        Err(ParseError::InvalidSwitch(word)) => {
            streams.write_stderr_line(&format!("Invalid switch - \"{word}\"."))?;
            shell.set_command_status(1);
            return Ok(crate::shell::ControlFlow::Continue);
        }
        Err(ParseError::MissingDirectory) => {
            streams.write_stderr_line("The system cannot execute the specified program.")?;
            return shell.complete_with_status(9020);
        }
        Err(ParseError::InvalidParameter(value)) => {
            streams.write_stderr_line(&format!(
                "The system cannot accept the START command parameter {value}."
            ))?;
            shell.set_command_status(1);
            return Ok(crate::shell::ControlFlow::Continue);
        }
        Err(ParseError::Unsupported(word)) => {
            streams.write_stderr_line(&format!("START {word} is unavailable in Batchnix."))?;
            return shell.complete_with_status(1);
        }
    };
    shell.start_command(request, streams)
}

enum ParseError<'a> {
    InvalidSwitch(&'a str),
    MissingDirectory,
    InvalidParameter(String),
    Unsupported(&'a str),
}

fn parse(mut argument_tail: &str) -> Result<StartRequest<'_>, ParseError<'_>> {
    let mut request = StartRequest::default();
    let mut seen_title = false;
    let mut in_group = false;
    loop {
        let (mut word, mut rest) = split_first_raw_word(argument_tail);
        // Stop splitting at the program. It owns all remaining arguments.
        // A suffix of a switch group cannot become the program to run,
        // even when it happens to spell a real absolute path.
        let switch = in_group || super::options::is_switch(word);
        in_group = false;
        if switch
            && let Some(end) = compact::next_slash(word)
            && !word.get(..2).is_some_and(|s| s.eq_ignore_ascii_case("/d"))
        {
            in_group = true;
            word = &word[..end];
            rest = &argument_tail.trim_start()[end..];
        }
        // A quoted program name looks like a window title here. An empty title
        // lets START accept the following quoted word as the executable path.
        if !seen_title && word.starts_with('"') {
            seen_title = true;
        } else if switch && let Some(option) = word.strip_prefix('/') {
            match option.to_ascii_lowercase().as_str() {
                "b" => request.background = true,
                "wait" => request.wait = true,
                "i" => request.initial_environment = true,
                "min" | "max" | "separate" | "shared" => {}
                "low" => request.priority = Priority::Low,
                "normal" => request.priority = Priority::Normal,
                "high" => request.priority = Priority::High,
                "realtime" => request.priority = Priority::Realtime,
                "abovenormal" => request.priority = Priority::AboveNormal,
                "belownormal" => request.priority = Priority::BelowNormal,
                "node" | "affinity" | "machine" => {
                    let (value, _) = split_first_raw_word(rest);
                    let value = decode_command_name(value).into_owned();
                    let valid = match option.to_ascii_lowercase().as_str() {
                        "node" => value.parse::<u16>().is_ok(),
                        "affinity" => u64::from_str_radix(&value, 16).is_ok(),
                        _ => matches!(
                            value.to_ascii_lowercase().as_str(),
                            "x86" | "amd64" | "arm" | "arm64"
                        ),
                    };
                    return Err(if valid {
                        ParseError::Unsupported(word)
                    } else {
                        ParseError::InvalidParameter(value)
                    });
                }
                "d" => {
                    let (directory, after) = split_first_raw_word(rest);
                    if directory.is_empty() {
                        return Err(ParseError::MissingDirectory);
                    }
                    request.directory = Some(decode_command_name(directory).into_owned());
                    argument_tail = after;
                    continue;
                }
                _ if option.starts_with(['d', 'D']) => {
                    request.directory = Some(decode_command_name(&option[1..]).into_owned());
                }
                _ => return Err(ParseError::InvalidSwitch(word)),
            }
        } else {
            request.command = argument_tail;
            return Ok(request);
        }
        argument_tail = rest;
    }
}
