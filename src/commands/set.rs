//! SET environment operations, arithmetic expressions, and prompt input.

mod arithmetic;

use std::io::{self, Write};

use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    // /A and /P consume exactly two bytes. Keep the expression or prompt
    // intact, including any division operators and literal slashes.
    let (flag, rest) = argument_tail
        .split_at_checked(2)
        .unwrap_or(("", argument_tail));
    if shell.extensions && flag.eq_ignore_ascii_case("/a") {
        let expression = rest.trim().trim_matches('"');
        let value = arithmetic::evaluate(&mut shell.env, expression).map_err(io::Error::other)?;
        if !shell.in_batch() {
            streams.write_stdout_line(&value.to_string())?;
        }
        return if shell.in_cmd_script() {
            shell.complete_with_status(0)
        } else {
            shell.succeed_preserving_errorlevel()
        };
    }
    if shell.extensions && flag.eq_ignore_ascii_case("/p") {
        let expression = rest.trim().trim_matches('"');
        let (name, prompt) = expression
            .split_once('=')
            .ok_or_else(|| io::Error::other("SET /P requires a variable"))?;
        streams.write_stdout_text(prompt)?;
        streams.stdout_mut().flush()?;
        let Some(value) = streams.read_line()?.filter(|value| !value.is_empty()) else {
            return shell.complete_with_status(1);
        };
        shell.env.insert(name.into(), value);
        return if shell.in_cmd_script() {
            shell.complete_with_status(0)
        } else {
            shell.succeed_preserving_errorlevel()
        };
    }
    let text = syntax::unescape_carets(argument_tail);
    let text = if let Some(quoted) = text.strip_prefix('"') {
        quoted.rsplit_once('"').map_or(quoted, |(body, _)| body)
    } else {
        &text
    };
    if let Some((name, value)) = text.split_once('=') {
        if name.is_empty() {
            return Err(io::Error::other("Missing variable name"));
        }
        if value.is_empty() {
            shell.env.remove(name);
        } else {
            shell.env.insert(name.into(), value.into());
        }
        return if shell.in_cmd_script() {
            shell.complete_with_status(0)
        } else {
            shell.succeed_preserving_errorlevel()
        };
    }
    let mut found = false;
    for (key, value) in shell.env.prefixed(text.trim()) {
        streams.write_stdout_line(&format!("{key}={value}"))?;
        found = true;
    }
    if found {
        shell.succeed_preserving_errorlevel()
    } else {
        streams.write_stderr_line(&format!("Environment variable {text} not defined"))?;
        shell.complete_with_status(1)
    }
}
