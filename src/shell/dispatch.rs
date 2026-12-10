//! Dispatch to shell commands, batch files, and native programs.

use std::io;

use super::{ControlFlow, ExecutionResult, Shell, is_batch, launch};
use crate::syntax::{CmdSwitch, CommandMode};
use crate::{
    commands,
    filesystem::ShellPaths,
    io::{OutputEncoding, Streams},
    syntax,
};

impl Shell {
    pub(crate) fn dispatch(
        &mut self,
        command_text: &str,
        streams: &mut Streams,
    ) -> ExecutionResult {
        let (raw_command_word, argument_tail) = syntax::split_first_raw_word(command_text);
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
        // A program in the current directory can shadow a bundled companion.
        // An explicit path bypasses companion lookup and PATH search.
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
            && let Some(code) = self.execute_nested_cmd(command_text, argument_tail, streams)?
        {
            return self.complete_with_status(code);
        }
        // Batch command names have extra delimiters. Apply that spelling only after
        // confirming it names a script, since native program names can contain them.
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
            return self.invoke_batch(&path, &arg0, argument_tail, streams);
        }
        if self.executable.as_ref().is_some_and(|exe| {
            exe.file_name() == path.file_name()
                && (exe.as_path() == path
                    || exe
                        .canonicalize()
                        .ok()
                        .zip(path.canonicalize().ok())
                        .is_some_and(|(a, b)| a == b))
        }) && let Some(code) = self.execute_nested_cmd(command_text, argument_tail, streams)?
        {
            return self.complete_with_status(code);
        }
        let mut process = self.build_child_command(&path, streams)?;
        launch::append_native_arguments(&mut process, argument_tail);
        let status = process.status()?;
        self.complete_with_status(status.code().unwrap_or(130))
    }

    fn invoke_batch(
        &mut self,
        path: &std::path::Path,
        name: &str,
        argument_tail: &str,
        streams: &mut Streams,
    ) -> ExecutionResult {
        let caller = self.in_batch();
        match self.execute_batch_script(path, name, argument_tail, streams)? {
            ControlFlow::ExitShell => Ok(ControlFlow::ExitShell),
            _ if caller => Ok(ControlFlow::ReturnFromBatch),
            _ => Ok(ControlFlow::Continue),
        }
    }

    pub(crate) fn apply_cmd_switch(&mut self, switch: CmdSwitch, streams: &mut Streams) {
        match switch {
            CmdSwitch::Extensions(enabled) => self.extensions = enabled,
            CmdSwitch::DelayedExpansion(enabled) => self.delayed = enabled,
            CmdSwitch::Quiet => self.echo = false,
            CmdSwitch::OemOutput => streams.output_encoding = OutputEncoding::Oem437,
            CmdSwitch::UnicodeOutput => streams.output_encoding = OutputEncoding::Utf16Le,
            CmdSwitch::DisableAutoRun | CmdSwitch::StripCommandQuotes | CmdSwitch::Command(_) => {}
        }
    }

    pub(crate) fn execute_cmd_command(
        &mut self,
        mode: CommandMode,
        command: &str,
        streams: &mut Streams,
    ) -> io::Result<i32> {
        let flow = self.execute_source(command, streams)?;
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
        let mut strip_quotes = false;
        loop {
            let (option, rest) = syntax::split_first_raw_word(argument_tail);
            match CmdSwitch::parse(option) {
                Some(CmdSwitch::Command(mode)) => {
                    let command = if strip_quotes {
                        syntax::strip_command_quotes(rest)
                    } else {
                        syntax::strip_outer_quotes(rest).into()
                    };
                    return child
                        .execute_cmd_command(mode, &command, &mut streams)
                        .map(Some);
                }
                Some(CmdSwitch::StripCommandQuotes) => strip_quotes = true,
                Some(switch) => child.apply_cmd_switch(switch, &mut streams),
                None => return Ok(None),
            }
            argument_tail = rest;
        }
    }
}
