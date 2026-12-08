//! ECHO output and echo mode.

use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::unescape_carets;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    match argument_tail.trim() {
        word if word.eq_ignore_ascii_case("on") => {
            shell.echo = true;
            shell.succeed_preserving_errorlevel()
        }
        word if word.eq_ignore_ascii_case("off") => {
            shell.echo = false;
            shell.succeed_preserving_errorlevel()
        }
        "" => {
            streams.write_stdout_line(if shell.echo {
                "ECHO is on."
            } else {
                "ECHO is off."
            })?;
            shell.succeed_preserving_errorlevel()
        }
        _ => {
            streams.write_stdout_line(&unescape_carets(argument_tail))?;
            shell.succeed_preserving_errorlevel()
        }
    }
}
