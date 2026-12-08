//! TIMEOUT countdown and key handling.

use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

use super::options::require_operand;
use crate::io::Streams;
use crate::io::terminal::key;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::decode_argument_words;

const INVALID_TIMEOUT: &str =
    "ERROR: Invalid value for timeout (/T) specified. Valid range is -1 to 99999.";

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let Options {
        timeout_seconds,
        ignore_regular_keys,
    } = parse(argument_tail)?;
    if !streams.stdin().is_terminal() {
        streams.write_stderr_line(
            "ERROR: Input redirection is not supported, exiting the process immediately.",
        )?;
        return shell.complete_with_status(1);
    }
    let start = Instant::now();
    let wait = u64::try_from(timeout_seconds).ok().map(Duration::from_secs);
    let mut displayed_seconds = None;
    if wait.is_none() {
        let key_name = if ignore_regular_keys {
            "CTRL+C"
        } else {
            "any key"
        };
        write!(streams.stdout_mut(), "Press {key_name} to continue ...")?;
        streams.stdout_mut().flush()?;
    }
    loop {
        let remaining = wait.map(|duration| duration.saturating_sub(start.elapsed()));
        if let Some(duration) = remaining {
            let seconds = duration.as_secs() + u64::from(duration.subsec_nanos() != 0);
            if displayed_seconds != Some(seconds) {
                if displayed_seconds.is_none() {
                    streams.stdout_mut().write_line_ending()?;
                }
                let action = if ignore_regular_keys {
                    "CTRL+C to quit"
                } else {
                    "any key to continue"
                };
                let width = timeout_seconds.to_string().len();
                write!(
                    streams.stdout_mut(),
                    "\rWaiting for {seconds:>width$} seconds, press {action} ..."
                )?;
                streams.stdout_mut().flush()?;
                displayed_seconds = Some(seconds);
            }
            if duration.is_zero() {
                break;
            }
        }
        let tick = remaining.map(|left| left.min(Duration::from_secs(1)));
        if let Some(ch) = key(streams, tick)?
            && (!ignore_regular_keys || ch == '\x03')
        {
            break;
        }
    }
    streams.write_stdout_line("")?;
    shell.complete_with_status(0)
}

struct Options {
    timeout_seconds: i32,
    ignore_regular_keys: bool,
}

fn parse(argument_tail: &str) -> io::Result<Options> {
    let mut args = decode_argument_words(argument_tail).into_iter();
    let mut timeout_seconds = None;
    let mut ignore_regular_keys = false;
    while let Some(arg) = args.next() {
        match arg.to_ascii_uppercase().as_str() {
            "/T" => {
                timeout_seconds = Some(
                    require_operand(&mut args, "/T")?
                        .parse::<i32>()
                        .map_err(|_| io::Error::other(INVALID_TIMEOUT))?,
                )
            }
            "/NOBREAK" => ignore_regular_keys = true,
            _ => return Err(io::Error::other(format!("Invalid TIMEOUT option: {arg}"))),
        }
    }
    let timeout_seconds = timeout_seconds
        .filter(|n| (-1..=99999).contains(n))
        .ok_or_else(|| io::Error::other(INVALID_TIMEOUT))?;
    Ok(Options {
        timeout_seconds,
        ignore_regular_keys,
    })
}
