//! EXIT shell and batch return behavior.

use std::io;

use crate::io::Streams;
use crate::shell::{ControlFlow, ExecutionResult, Shell};
use crate::syntax::decode_argument_words;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    _streams: &mut Streams,
) -> ExecutionResult {
    let mut args = decode_argument_words(argument_tail).into_iter();
    let first = args.next();
    let batch = first
        .as_deref()
        .is_some_and(|arg| arg.eq_ignore_ascii_case("/b"));
    let status = if batch { args.next() } else { first };
    let return_to_batch = batch && shell.in_batch();
    if let Some(code) = status {
        shell.complete_with_status(
            code.parse()
                .map_err(|_| io::Error::other("Invalid exit code"))?,
        )?;
    } else if return_to_batch {
        shell.succeed_preserving_errorlevel()?;
    } else {
        shell.set_command_status(shell.errorlevel());
    }
    Ok(if return_to_batch {
        ControlFlow::ReturnFromBatch
    } else {
        ControlFlow::ExitShell
    })
}
