//! COMP command-line options and interactive retries.

mod compare;

use std::io::{self, Write};

use super::compact::{self, Argument};
use crate::{
    io::Streams,
    shell::{ExecutionResult, Shell},
    syntax::{ArgumentTail, decode_argument_words},
};

pub(super) fn run(
    shell: &mut Shell,
    arguments: ArgumentTail<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    let mut options = Options::default();
    let mut operands = Vec::new();
    for part in compact::scan(arguments) {
        let arg = part.decode();
        if let Argument::Switch(_) = part {
            if let Err(error) = options.switch(&arg) {
                return shell.complete_with_status(diagnostic(streams, &error)?);
            }
        } else {
            operands.push(arg);
        }
    }
    if operands.len() > 2 {
        return shell.complete_with_status(diagnostic(streams, "Bad command line syntax")?);
    }

    loop {
        let prompted = operands.len() < 2;
        if operands.is_empty()
            && let Some(first) = prompt(streams, "Name of first file to compare: ")?
        {
            operands.push(first);
        }
        if operands.len() < 2
            && let Some(second) = prompt(streams, "Name of second file to compare: ")?
            && operands.len() == 1
        {
            operands.push(second);
        }
        let [left, right] = operands.as_slice() else {
            return shell.complete_with_status(diagnostic(streams, "Unexpected end of file")?);
        };
        if prompted && !options.once {
            while let Some(input) = prompt(streams, "Option: ")? {
                if input.trim().is_empty() {
                    break;
                }
                for arg in decode_argument_words(&input) {
                    if let Err(error) = options.switch(&arg) {
                        if arg.to_ascii_uppercase().starts_with("/N") {
                            streams.write_stdout_line("Format for /n switch is /n=XXXX")?;
                        } else {
                            return shell.complete_with_status(diagnostic(streams, &error)?);
                        }
                    }
                }
            }
        }

        let status = compare::pairs(shell, streams, left, right, &options)?;
        if options.once {
            return shell.complete_with_status(status);
        }
        loop {
            let Some(answer) = prompt(streams, "Compare more files (Y/N) ? ")? else {
                streams
                    .stderr_mut()
                    .write_all(b"Compare more files (Y/N) ? Name of first file to compare: ")?;
                return shell.complete_with_status(diagnostic(streams, "Unexpected end of file")?);
            };
            match answer.bytes().next().map(|byte| byte.to_ascii_uppercase()) {
                Some(b'N') => return shell.complete_with_status(status),
                Some(b'Y') => break,
                _ => {}
            }
        }
        operands.clear();
        options = Options::default();
    }
}

#[derive(Clone, Copy, Default)]
enum Display {
    #[default]
    Hex,
    Decimal,
    Character,
}

#[derive(Default)]
struct Options {
    display: Display,
    lines: bool,
    limit: u64,
    ignore_case: bool,
    offline: bool,
    once: bool,
}

impl Options {
    fn switch(&mut self, arg: &str) -> Result<(), String> {
        let invalid = || format!("Invalid switch - {arg}");
        match arg.to_ascii_uppercase().as_str() {
            "/A" => self.display = Display::Character,
            "/D" => self.display = Display::Decimal,
            "/L" => self.lines = true,
            "/C" => self.ignore_case = true,
            "/OFF" | "/OFFLINE" => self.offline = true,
            "/M" => self.once = true,
            upper if upper.starts_with("/N=") => {
                let n: i32 = upper[3..].parse().map_err(|_| invalid())?;
                self.limit = n
                    .try_into()
                    .map_err(|_| format!("Bad numeric argument:\n{arg}"))?;
                self.lines |= n > 0;
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }
}

fn prompt(streams: &mut Streams, message: &str) -> io::Result<Option<String>> {
    streams.stderr_mut().write_all(message.as_bytes())?;
    streams.stderr_mut().flush()?;
    streams.stdout_mut().flush()?;
    let input = streams.read_line()?;
    if let Some(line) = &input
        && !streams.stdin().is_terminal()
    {
        streams.write_stdout_line(line)?;
    }
    Ok(input)
}

fn diagnostic(streams: &mut Streams, message: &str) -> io::Result<i32> {
    for line in message.split('\n') {
        streams.write_stdout_line(line)?;
    }
    streams.write_stdout_line("")?;
    Ok(2)
}
