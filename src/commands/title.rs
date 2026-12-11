//! Set the title only on a live terminal.

use crate::{
    io::Streams,
    shell::{ExecutionResult, Shell},
};

pub(super) fn run(shell: &mut Shell, tail: &str, streams: &mut Streams) -> ExecutionResult {
    if streams.stdout().is_terminal() {
        let title: String = crate::syntax::unescape_carets(tail)
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        crossterm::execute!(streams.stdout_mut(), crossterm::terminal::SetTitle(title))?;
    }
    shell.succeed_preserving_errorlevel()
}
