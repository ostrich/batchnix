//! CLS screen clearing and redirected output.

use std::io::Write;

use crate::io::Streams;
use crate::io::terminal::clear_screen;
use crate::shell::{ExecutionResult, Shell};

pub(super) fn run(
    shell: &mut Shell,
    _argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    if streams.stdout().is_terminal() {
        clear_screen(streams.stdout_mut())?;
    } else {
        streams.stdout_mut().write_all(b"\x0c")?;
    }
    shell.succeed_preserving_errorlevel()
}
