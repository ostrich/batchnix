//! DATE and TIME share CMD's prompt and blank-input behavior.

use crate::{
    calendar::{self, Date, Time},
    io::Streams,
    shell::{ExecutionResult, Shell},
};

pub(super) fn date(shell: &mut Shell, tail: &str, streams: &mut Streams) -> ExecutionResult {
    run(shell, tail, streams, true)
}

pub(super) fn time(shell: &mut Shell, tail: &str, streams: &mut Streams) -> ExecutionResult {
    run(shell, tail, streams, false)
}

fn run(shell: &mut Shell, tail: &str, streams: &mut Streams, date: bool) -> ExecutionResult {
    let name = if date { "date" } else { "time" };
    let mut input = tail.trim().to_owned();
    let brief = input.eq_ignore_ascii_case("/t") && shell.extensions;
    if brief || input.is_empty() {
        let now = calendar::now();
        let current = if date {
            format!("{} ", calendar::cmd_date(now))
        } else if brief {
            now.strftime("%I:%M %p").to_string()
        } else {
            calendar::cmd_time(now)
        };
        if brief {
            streams.write_stdout_line(&current)?;
            return shell.succeed_preserving_errorlevel();
        }
        streams.write_stdout_line(&format!("The current {name} is: {current}"))?;
    }
    loop {
        if input.is_empty() {
            streams.write_stdout_text(if date {
                "Enter the new date: (mm-dd-yy) "
            } else {
                "Enter the new time: "
            })?;
            use std::io::Write;
            streams.stdout_mut().flush()?;
            input = streams.read_line()?.unwrap_or_default().trim().to_owned();
            if !streams.stdin().is_terminal() {
                streams.write_stdout_line("")?;
            }
            if input.is_empty() {
                return shell.succeed_preserving_errorlevel();
            }
        }
        let valid = if date {
            let value = input.replace(['/', '.'], "-");
            ["%m-%d-%Y", "%m-%d-%y"]
                .iter()
                .any(|format| Date::strptime(format, &value).is_ok())
        } else {
            valid_time(&input)
        };
        if valid {
            streams.write_stderr_line("A required privilege is not held by the client.")?;
            return shell.complete_with_status(1);
        }
        streams.write_stdout_line(&format!("The system cannot accept the {name} entered."))?;
        input.clear();
    }
}

fn valid_time(input: &str) -> bool {
    // TIME only checks validity. Accept extra fractional digits without
    // asking the calendar library to represent sub-nanosecond precision.
    let value = match input.split_once('.') {
        Some((clock, digits)) if digits.len() > 9 && digits.bytes().all(|b| b.is_ascii_digit()) => {
            &input[..clock.len() + 10]
        }
        _ => input,
    };
    ["%H:%M", "%H:%M:%S%.f", "%I:%M %p", "%I:%M%p"]
        .iter()
        .any(|format| Time::strptime(format, value).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_validates_the_entire_fraction() {
        for value in ["1:02", "12:34 PM", "8:59am", "21:23:42.1234567890"] {
            assert!(valid_time(value), "{value}");
        }
        for value in ["24:00", "8:60", "1:02:03.123456789x", "1:02:03."] {
            assert!(!valid_time(value), "{value}");
        }
    }
}
