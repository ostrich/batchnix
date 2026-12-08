//! SETLOCAL options and ENDLOCAL restoration entry points.

use std::io;

use crate::io::Streams;
use crate::shell::{ExecutionResult, ExpansionModes, Shell};
use crate::syntax::decode_argument_words;

pub(super) fn setlocal(shell: &mut Shell, argument_tail: &str, _: &mut Streams) -> ExecutionResult {
    if !shell.in_batch() {
        return shell.succeed_preserving_errorlevel();
    }
    let mut options = ExpansionModes {
        extensions: shell.extensions,
        delayed: shell.delayed,
    };
    if argument_tail.is_empty() {
        return if options.extensions {
            shell.begin_scope(options)
        } else {
            shell.succeed_preserving_errorlevel()
        };
    }
    let args = decode_argument_words(argument_tail);
    if !shell.extensions
        && !args
            .iter()
            .any(|arg| arg.eq_ignore_ascii_case("enableextensions"))
    {
        return shell.succeed_preserving_errorlevel();
    }
    for arg in args {
        match arg.to_ascii_lowercase().as_str() {
            "enableextensions" => options.extensions = true,
            "disableextensions" => options.extensions = false,
            "enabledelayedexpansion" => options.delayed = true,
            "disabledelayedexpansion" => options.delayed = false,
            _ => return Err(io::Error::other("Invalid parameter to SETLOCAL command")),
        }
    }
    shell.begin_scope(options)
}

pub(super) fn endlocal(shell: &mut Shell, _: &str, _: &mut Streams) -> ExecutionResult {
    shell.restore()
}
