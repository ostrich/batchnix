//! Apply DOS color numbers to the current terminal.

use crate::{
    io::Streams,
    shell::{ExecutionResult, Shell},
};

pub(super) fn run(shell: &mut Shell, tail: &str, streams: &mut Streams) -> ExecutionResult {
    let value = tail.trim();
    let color = if value.is_empty() {
        None
    } else {
        if value.len() > 2 || !value.bytes().all(|v| v.is_ascii_hexdigit()) {
            for line in include_str!("help/color.txt").lines() {
                streams.write_stdout_line(line)?;
            }
            return shell.succeed_preserving_errorlevel();
        }
        let code = u8::from_str_radix(value, 16).unwrap();
        if code >> 4 == code & 15 {
            return shell.complete_with_status(1);
        }
        Some(code)
    };
    if streams.stdout().is_terminal() {
        crate::io::terminal::set_colors(streams.stdout_mut(), color)?;
    }
    shell.complete_with_status(0)
}
