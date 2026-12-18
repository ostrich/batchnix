//! Interactive line editing, history, and completion.

use std::{
    borrow::Cow,
    io::{self, Write},
};

use super::completion::{completion_replacement, completion_word};
use crate::filesystem::ShellPaths;
use crate::io::Streams;
use crate::platform::interrupt;
use crate::shell::{ControlFlow, Shell};
use crate::syntax;

struct EditorHelper {
    completion: bool,
    paths: ShellPaths,
    completer: rustyline::completion::FilenameCompleter,
}

impl rustyline::Helper for EditorHelper {}
impl rustyline::hint::Hinter for EditorHelper {
    type Hint = String;
}
impl rustyline::highlight::Highlighter for EditorHelper {}
impl rustyline::validate::Validator for EditorHelper {}
impl rustyline::completion::Completer for EditorHelper {
    type Candidate = rustyline::completion::Pair;
    fn complete(
        &self,
        line: &str,
        pos: usize,
        context: &rustyline::Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Self::Candidate>)> {
        if !self.completion {
            return Ok((pos, Vec::new()));
        }
        let (start, token, quote) = completion_word(&line[..pos]);
        let end = token.rfind(['/', '\\']).map_or(0, |i| i + 1);
        let (directory, prefix) = token.split_at(end);
        let prefix = prefix.to_lowercase();
        if let Ok(path) = self.paths.resolve_path(directory)
            && let Ok(entries) = path.read_dir()
        {
            let mut results = Vec::new();
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.to_lowercase().starts_with(&prefix) {
                    let suffix = if entry.path().is_dir() { "/" } else { "" };
                    results.push(rustyline::completion::Pair {
                        replacement: completion_replacement(directory, &name, suffix, quote),
                        display: name.into_owned(),
                    });
                }
            }
            results.sort_by(|a, b| a.display.cmp(&b.display));
            return Ok((start, results));
        }
        self.completer.complete(line, pos, context)
    }
}

pub(super) fn has_terminal(streams: &Streams) -> bool {
    streams.stdin().is_terminal() && streams.stdout().is_terminal()
}

/// Returns whether the shell read an explicit EXIT rather than reaching EOF.
pub(crate) fn repl(shell: &mut Shell, streams: &mut Streams, keep_open: bool) -> io::Result<bool> {
    // Use the command stream directly for redirected sessions. In /K mode
    // this still emits the prompt before attempting the next read.
    if !has_terminal(streams) {
        loop {
            if keep_open {
                streams.write_stdout_line("")?;
                streams.write_stdout_text(&shell.render_prompt())?;
                streams.stdout_mut().flush()?;
            }
            let Some(line) = streams.read_line()? else {
                return Ok(false);
            };
            let mut line = Cow::Owned(line);
            syntax::read_continuations(&mut line, || streams.read_line())?;
            if matches!(
                shell.execute_source(&line, streams)?,
                ControlFlow::ExitShell
            ) {
                return Ok(true);
            }
        }
    }
    let mut editor = rustyline::Editor::<EditorHelper, rustyline::history::DefaultHistory>::new()
        .map_err(io::Error::other)?;
    // Rustyline registers its terminal handlers when constructed. Register
    // ours afterward so Ctrl+C reaches the interpreter when a script runs.
    let mut interrupts = interrupt::install_interrupt_handler()?;
    editor.set_helper(Some(EditorHelper {
        completion: shell.completion,
        paths: shell.paths.clone(),
        completer: rustyline::completion::FilenameCompleter::new(),
    }));
    loop {
        if std::mem::take(&mut shell.doskey.reset) {
            use rustyline::config::Configurer;
            editor.clear_history().map_err(io::Error::other)?;
            editor
                .set_max_history_size(shell.doskey.limit)
                .map_err(io::Error::other)?;
            for entry in &shell.doskey.history {
                editor
                    .add_history_entry(entry.as_str())
                    .map_err(io::Error::other)?;
            }
        }
        // Commands can change the active drive or directory between prompts.
        // Refresh the completion context after those changes.
        editor.helper_mut().unwrap().paths = shell.paths.clone();
        let mut line = match editor.readline(&shell.render_prompt()) {
            Ok(line) => Cow::Owned(line),
            Err(rustyline::error::ReadlineError::Interrupted) => continue,
            Err(rustyline::error::ReadlineError::Eof) => break,
            Err(error) => return Err(io::Error::other(error)),
        };
        let complete = syntax::read_continuations(&mut line, || match editor.readline("More? ") {
            Ok(next) => Ok(Some(next)),
            Err(
                rustyline::error::ReadlineError::Interrupted | rustyline::error::ReadlineError::Eof,
            ) => Ok(None),
            Err(error) => Err(io::Error::other(error)),
        })?;
        if !complete || line.trim().is_empty() {
            continue;
        }
        editor
            .add_history_entry(line.as_ref())
            .map_err(io::Error::other)?;
        for command in shell.doskey.enter(&line) {
            if matches!(
                shell.execute_interactive(interrupts.begin_command(), &command, streams)?,
                ControlFlow::ExitShell
            ) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
