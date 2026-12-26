//! Dispatch to shell commands, batch files, and native programs.

use std::{borrow::Cow, io};

use super::diagnostics::Observation;
use super::{ControlFlow, ExecutionResult, Shell, is_batch, launch};
use crate::syntax::{CmdSwitch, CommandMode, CommandQuotes};
use crate::{
    commands,
    filesystem::ShellPaths,
    io::{OutputEncoding, Streams},
    syntax,
};

/// A command with FOR variables and delayed values expanded. Its arguments
/// still contain the quotes and carets that the command parser needs.
pub(crate) struct ExpandedCommand<'a>(pub(super) Cow<'a, str>);

#[cfg(windows)]
impl ExpandedCommand<'static> {
    pub(crate) fn forwarded(command: String) -> Self {
        Self(Cow::Owned(command))
    }
}

impl Shell {
    pub(crate) fn dispatch(
        &mut self,
        command: ExpandedCommand<'_>,
        streams: &mut Streams,
    ) -> ExecutionResult {
        streams.code_page = self.active_page();
        // Keep the host's default text encoding until a script explicitly
        // selects a page. /U takes precedence even after CHCP.
        if streams.output_encoding == OutputEncoding::Default
            && self
                .console_code_page
                .load(std::sync::atomic::Ordering::Relaxed)
                != 0
        {
            streams.output_encoding = OutputEncoding::ConsolePage;
        }
        let command_text = command.0.as_ref();
        self.observe(Observation::Run(command_text));
        let (raw_command_word, tail) = syntax::split_first_raw_word(command_text);
        // Check the original path first, including PATHEXT. A real dir/w
        // program takes precedence over the compact spelling of DIR /W.
        let (raw_command_word, tail) = if let Some(prefix) =
            commands::attached_command(raw_command_word)
            && !self.explicit_program_path(&syntax::decode_command_name(raw_command_word))
        {
            (prefix, &command_text.trim_start()[prefix.len()..])
        } else {
            (raw_command_word, tail)
        };
        let argument_tail = syntax::ArgumentTail::new(tail);
        let name = syntax::decode_command_name(raw_command_word);
        let embedded_quotes = !raw_command_word.starts_with('"') && raw_command_word.contains('"');
        let name = if embedded_quotes {
            name.trim_end_matches([' ', '\t'])
        } else {
            name.as_ref()
        };
        if name.len() == 2
            && let Some((drive, "")) = ShellPaths::drive_prefix(name)
        {
            self.paths.switch_drive(drive)?;
            return self.succeed_preserving_errorlevel();
        }
        if let Some(result) = commands::builtin(self, name, argument_tail, command_text, streams) {
            return result;
        }
        let has_explicit_path = name.contains(['/', '\\', ':']);
        #[cfg(not(windows))]
        if has_explicit_path
            && name.eq_ignore_ascii_case(&format!(
                "{}\\System32\\chcp.com",
                self.env.get("SYSTEMROOT").map_or("", String::as_str)
            ))
            && self.find_program(name).is_none()
        {
            return commands::companion(self, "CHCP", argument_tail, streams).unwrap();
        }
        // Check the current directory before using a bundled command.
        // If the user supplied a path, look only there.
        let local_program = if has_explicit_path {
            None
        } else {
            self.find_program_at_path(name)
        };
        if local_program.is_none()
            && !has_explicit_path
            && let Some(result) = commands::companion(self, name, argument_tail, streams)
        {
            return result;
        }
        if local_program.is_none()
            && !has_explicit_path
            && matches!(name.to_ascii_lowercase().as_str(), "cmd" | "cmd.exe")
            && let Some(code) =
                self.execute_nested_cmd(command_text, argument_tail.source(), streams)?
        {
            return self.complete_with_status(code);
        }
        // CMD can read `job.cmd,arg` as a script followed by an argument.
        // Try that split only for scripts, since a comma can also be part
        // of a program's filename.
        if raw_command_word.contains([',', ';', '=']) {
            let (batch_word, batch_tail) = syntax::split_batch_word(command_text);
            if batch_word != raw_command_word
                && let Some(path) = self.find_program(&syntax::decode_command_name(batch_word))
                && is_batch(&path)
            {
                return self.invoke_batch(&path, batch_word, batch_tail.trim_start(), streams);
            }
        }
        let Some(path) = local_program.or_else(|| {
            if has_explicit_path {
                self.find_program_at_path(name)
            } else {
                self.find_program_on_path(name)
            }
        }) else {
            let name = if embedded_quotes {
                raw_command_word
            } else {
                name
            };
            streams.write_stderr_line(&format!(
                "'{name}' is not recognized as an internal or external command,"
            ))?;
            streams.write_stderr_line("operable program or batch file.")?;
            return self.complete_with_status(9009);
        };
        if is_batch(&path) {
            let arg0 = syntax::unescape_carets(raw_command_word);
            return self.invoke_batch(&path, &arg0, argument_tail.source(), streams);
        }
        if self.executable.as_ref().is_some_and(|exe| {
            exe.file_name() == path.file_name()
                && (exe.as_path() == path
                    || exe
                        .canonicalize()
                        .ok()
                        .zip(path.canonicalize().ok())
                        .is_some_and(|(a, b)| a == b))
        }) && let Some(code) =
            self.execute_nested_cmd(command_text, argument_tail.source(), streams)?
        {
            return self.complete_with_status(code);
        }
        let mut process = self.build_child_command(&path, streams)?;
        launch::append_native_arguments(&mut process, argument_tail);
        let status = if self.debug.is_some() {
            self.debug_wait(&mut process)?
        } else {
            process.status()?
        };
        self.complete_with_status(status.code().unwrap_or(130))
    }

    pub(crate) fn apply_cmd_switch(
        &mut self,
        switch: CmdSwitch,
        streams: &mut Streams,
    ) -> io::Result<()> {
        match switch {
            CmdSwitch::Extensions(enabled) => self.extensions = enabled,
            CmdSwitch::DelayedExpansion(enabled) => self.delayed = enabled,
            CmdSwitch::Completion(enabled) => self.completion = enabled,
            CmdSwitch::Color(code) => {
                if code >> 4 != code & 15 && streams.stdout().is_terminal() {
                    crate::io::terminal::set_colors(streams.stdout_mut(), Some(code))?;
                }
            }
            CmdSwitch::Quiet => self.quiet = true,
            CmdSwitch::OemOutput => streams.output_encoding = OutputEncoding::ConsolePage,
            CmdSwitch::UnicodeOutput => streams.output_encoding = OutputEncoding::Utf16Le,
            CmdSwitch::DisableAutoRun | CmdSwitch::StripCommandQuotes | CmdSwitch::Command(_) => {}
        }
        Ok(())
    }

    pub(crate) fn execute_cmd_command(
        &mut self,
        mode: CommandMode,
        command: &str,
        quotes: CommandQuotes,
        streams: &mut Streams,
    ) -> io::Result<i32> {
        // Without /S, CMD can keep a single pair of quotes around a
        // program path with spaces. The CLI also accepts an already decoded
        // argument like '"/bin/echo" "hello world"'. Its first and last
        // quotes belong to different words. Nested CMD sees raw source.
        let program = command
            .trim_start()
            .strip_prefix('"')
            .and_then(|s| s.split_once('"'));
        let preserve = quotes != CommandQuotes::Strip
            && program.is_some_and(|(name, rest)| {
                let explicit_path = quotes == CommandQuotes::Argument
                    && name.contains(['/', '\\'])
                    && rest.starts_with(char::is_whitespace);
                let single_pair = !rest.contains('"')
                    && name.contains(char::is_whitespace)
                    && !name.contains(['&', '<', '>', '(', ')', '@', '^', '|']);
                (explicit_path || single_pair)
                    && self
                        .expand_percent(name)
                        .is_ok_and(|path| self.find_program(&path).is_some())
            });
        let command = if preserve {
            Cow::Borrowed(command)
        } else {
            syntax::strip_command_quotes(command.trim_end())
        };
        let flow = self.execute_source(&command, streams)?;
        if mode == CommandMode::KeepOpen
            && !matches!(flow, ControlFlow::ExitShell)
            && !crate::cli::repl(self, streams, true)?
        {
            return Ok(0);
        }
        Ok(self.command_status())
    }

    fn execute_nested_cmd(
        &self,
        invocation: &str,
        mut argument_tail: &str,
        streams: &mut Streams,
    ) -> io::Result<Option<i32>> {
        let mut child = self.detached_child();
        child.command_line = Some(invocation.into());
        let mut streams = streams.clone();
        streams.output_encoding = OutputEncoding::Default;
        let mut quotes = CommandQuotes::Nested;
        loop {
            let (option, rest) = CmdSwitch::next_word(argument_tail);
            match CmdSwitch::parse(option) {
                Some(CmdSwitch::Command(mode)) => {
                    return child
                        .execute_cmd_command(mode, rest, quotes, &mut streams)
                        .map(Some);
                }
                Some(CmdSwitch::StripCommandQuotes) => quotes = CommandQuotes::Strip,
                Some(switch) => child.apply_cmd_switch(switch, &mut streams)?,
                None => return Ok(None),
            }
            argument_tail = rest;
        }
    }
}
