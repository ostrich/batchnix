//! REM command status.

use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};

pub(super) fn run(
    shell: &mut Shell,
    _argument_tail: &str,
    _streams: &mut Streams,
) -> ExecutionResult {
    shell.succeed_preserving_errorlevel()
}
