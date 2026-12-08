//! GOTO batch label selection.

use crate::io::Streams;
use crate::shell::{ControlFlow, ExecutionResult, Shell};
use crate::syntax::split_first_raw_word;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    _streams: &mut Streams,
) -> ExecutionResult {
    let (label, _) = split_first_raw_word(argument_tail);
    if label.is_empty() || !shell.in_batch() {
        return shell.complete_with_status(1);
    }
    shell.succeed_preserving_errorlevel()?;
    Ok(ControlFlow::JumpToLabel(label.into()))
}
