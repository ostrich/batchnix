//! Read or change the shell's program search path.

use crate::{
    io::Streams,
    shell::{ExecutionResult, Shell},
};

pub(super) fn run(shell: &mut Shell, tail: &str, streams: &mut Streams) -> ExecutionResult {
    let value = crate::syntax::unescape_carets(tail.trim_start_matches([' ', '\t', '=']));
    if tail.trim().is_empty() {
        streams.write_stdout_line(&format!(
            "PATH={}",
            shell.env.get("PATH").map_or("(null)", String::as_str)
        ))?;
    } else if value.trim() == ";" || value.is_empty() {
        shell.env.remove("PATH");
    } else {
        shell.env.insert("PATH".into(), value.into_owned());
    }
    shell.succeed_preserving_errorlevel()
}
