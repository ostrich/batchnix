//! Working-directory changes and the PUSHD/POPD directory stack.

use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};

pub(super) fn cd(shell: &mut Shell, argument_tail: &str, streams: &mut Streams) -> ExecutionResult {
    let (option, rest) = argument_tail
        .split_at_checked(2)
        .unwrap_or(("", argument_tail));
    let change_drive = option.eq_ignore_ascii_case("/d")
        && (!cfg!(unix)
            || rest.is_empty()
            || rest.starts_with(char::is_whitespace)
            || !std::path::Path::new(argument_tail).exists() && !rest.contains('/'));
    let path = path_operand(if change_drive { rest } else { argument_tail });
    if path.is_empty() {
        streams.write_stdout_line(&shell.paths.display_working_dir())?;
    } else if !change_drive
        && let Some((drive, "")) = crate::filesystem::ShellPaths::drive_prefix(&path)
    {
        if cfg!(windows) {
            streams
                .write_stdout_line(&shell.paths.display_path(&shell.paths.resolve_path(&path)?))?;
        } else {
            shell.paths.resolve_path(&path)?;
            streams.write_stdout_line(&shell.paths.display_drive_working_dir(drive))?;
        }
    } else {
        shell.paths.change_working_dir(&path, change_drive)?;
    }
    shell.succeed_preserving_errorlevel()
}

pub(super) fn pushd(
    shell: &mut Shell,
    argument_tail: &str,
    _streams: &mut Streams,
) -> ExecutionResult {
    shell.push_directory(&path_operand(argument_tail))?;
    shell.succeed_preserving_errorlevel()
}

pub(super) fn popd(
    shell: &mut Shell,
    _argument_tail: &str,
    _streams: &mut Streams,
) -> ExecutionResult {
    shell.pop_directory();
    shell.succeed_preserving_errorlevel()
}

fn path_operand(argument_tail: &str) -> String {
    argument_tail.trim().trim_matches('"').to_owned()
}
