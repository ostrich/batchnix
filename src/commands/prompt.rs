//! PROMPT environment updates.

use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::unescape_carets;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    _streams: &mut Streams,
) -> ExecutionResult {
    if argument_tail.is_empty() {
        shell.env.remove("PROMPT");
    } else {
        shell
            .env
            .insert("PROMPT".into(), unescape_carets(argument_tail).into_owned());
    }
    shell.succeed_preserving_errorlevel()
}
