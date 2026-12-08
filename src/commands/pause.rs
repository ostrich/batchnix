//! PAUSE prompt and key handling.

use std::io::Write;

use crate::io::Streams;
use crate::io::terminal::key;
use crate::shell::{ExecutionResult, Shell};

pub(super) fn run(
    shell: &mut Shell,
    _argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    streams.write_stdout_text("Press any key to continue . . . ")?;
    streams.stdout_mut().flush()?;
    key(streams, None)?;
    streams.write_stdout_line("")?;
    shell.succeed_preserving_errorlevel()
}
