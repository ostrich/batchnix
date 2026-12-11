//! DATE and TIME share CMD's prompt and blank-input behavior.

use chrono::{Local, NaiveDate, NaiveTime};

use crate::{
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
    let now = Local::now();
    let name = if date { "date" } else { "time" };
    let mut input = tail.trim().to_owned();
    if input.eq_ignore_ascii_case("/t") && shell.extensions {
        streams.write_stdout_line(
            &now.format(if date { "%a %m/%d/%Y " } else { "%I:%M %p" })
                .to_string(),
        )?;
        return shell.succeed_preserving_errorlevel();
    }
    if input.is_empty() {
        let current = if date {
            now.format("%a %m/%d/%Y ").to_string()
        } else {
            crate::shell::current_time()
        };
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
                .any(|format| NaiveDate::parse_from_str(&value, format).is_ok())
        } else {
            ["%H:%M", "%H:%M:%S%.f", "%I:%M %p", "%I:%M%p"]
                .iter()
                .any(|format| NaiveTime::parse_from_str(&input, format).is_ok())
        };
        if valid {
            streams.write_stderr_line("A required privilege is not held by the client.")?;
            return shell.complete_with_status(1);
        }
        streams.write_stdout_line(&format!("The system cannot accept the {name} entered."))?;
        input.clear();
    }
}
