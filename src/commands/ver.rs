//! VER version output.

use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};

pub(super) fn run(
    shell: &mut Shell,
    _argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    streams.write_stdout_line(&format!(
        "Batchnix {} ({})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS
    ))?;
    shell.succeed_preserving_errorlevel()
}
