//! Create and remove virtual drives in the current interpreter.

use crate::{
    io::Streams,
    shell::{ExecutionResult, Shell},
};

use crate::filesystem::ShellPaths;

pub(super) fn run(
    shell: &mut Shell,
    arguments: Vec<String>,
    streams: &mut Streams,
) -> ExecutionResult {
    if arguments.is_empty() {
        for (letter, root) in shell.paths.substitutions() {
            streams.write_stdout_line(&format!("{letter}:\\: => {}", root.display()))?;
        }
        return shell.complete_with_status(0);
    }
    if let [drive, path] = arguments.as_slice()
        && let Some((letter, "")) = ShellPaths::drive_prefix(drive)
        && !path.is_empty()
        && shell
            .substitute(letter, (!path.eq_ignore_ascii_case("/D")).then_some(path))
            .is_ok()
    {
        return shell.complete_with_status(0);
    }
    streams.write_stdout_line(&format!("Invalid parameter - {}", arguments[0]))?;
    shell.complete_with_status(1)
}
