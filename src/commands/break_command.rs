//! Windows accepts the old DOS BREAK setting without changing Ctrl+C handling.

use crate::{
    io::Streams,
    shell::{ExecutionResult, Shell},
};

pub(super) fn run(shell: &mut Shell, _: &str, _: &mut Streams) -> ExecutionResult {
    shell.succeed_preserving_errorlevel()
}
