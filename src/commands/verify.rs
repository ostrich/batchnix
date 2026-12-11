//! VERIFY state belongs to this shell, just like ECHO.

use crate::{
    io::Streams,
    shell::{ExecutionResult, Shell},
};

pub(super) fn run(shell: &mut Shell, tail: &str, streams: &mut Streams) -> ExecutionResult {
    match tail.trim().to_ascii_uppercase().as_str() {
        "" => streams.write_stdout_line(if shell.verify {
            "VERIFY is on."
        } else {
            "VERIFY is off."
        })?,
        "ON" => shell.verify = true,
        "OFF" => shell.verify = false,
        _ => {
            streams.write_stderr_line("An incorrect parameter was")?;
            streams.write_stderr_line("entered for the command.")?;
            return shell.complete_with_status(1);
        }
    }
    shell.succeed_preserving_errorlevel()
}
