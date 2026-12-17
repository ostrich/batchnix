//! Shell launch policy for native programs and START.

use std::path::Path;
use std::process::{Command, Stdio};
use std::{borrow::Cow, io};

use super::{ExecutionResult, Shell, is_batch};
use crate::commands;
use crate::io::Streams;
use crate::platform::process::{Priority, configure_start};
use crate::syntax::{
    CmdSwitch, decode_command_name, split_first_raw_word, strip_outer_quotes, unescape_carets,
};

#[derive(Default)]
pub(crate) struct StartRequest<'a> {
    pub(crate) directory: Option<String>,
    pub(crate) wait: bool,
    pub(crate) background: bool,
    pub(crate) initial_environment: bool,
    pub(crate) priority: Priority,
    pub(crate) command: &'a str,
}

impl Shell {
    pub(super) fn build_child_command(
        &self,
        path: &Path,
        streams: &Streams,
    ) -> io::Result<Command> {
        let mut process = Command::new(path);
        process
            .current_dir(self.paths.host_working_dir())
            .env_clear()
            .envs(self.env.iter())
            .stdin(streams.stdin().to_child_stdio(0)?)
            .stdout(streams.stdout().to_child_stdio(1)?)
            .stderr(streams.stderr().to_child_stdio(2)?);
        #[cfg(unix)]
        if let Ok(path) = std::env::join_paths(self.program_search_dirs()) {
            process.env("PATH", path);
        }
        Ok(process)
    }

    pub(crate) fn start_command(
        &mut self,
        request: StartRequest<'_>,
        streams: &mut Streams,
    ) -> ExecutionResult {
        let mut child_shell = self.detached_child();
        if request.initial_environment {
            child_shell.env = self.startup_env.fork();
        }
        let (program, argument_tail) = split_first_raw_word(request.command);
        let name = decode_command_name(program);
        // /I keeps program lookup in the original directory. /D still sets
        // the child's working directory.
        let original_lookup = request.initial_environment && request.directory.is_some();
        let found_before_change = original_lookup.then(|| child_shell.find_program(&name));
        if let Some(directory) = &request.directory
            && child_shell
                .paths
                .change_working_dir(directory, true)
                .is_err()
        {
            streams.write_stderr_line("The current directory is invalid.")?;
            return self.complete_with_status(9084);
        }
        let cmd = name.eq_ignore_ascii_case("cmd") || name.eq_ignore_ascii_case("cmd.exe");
        let found = found_before_change.unwrap_or_else(|| child_shell.find_program(&name));
        let batch = found.as_deref().is_some_and(is_batch);
        let internal = name.is_empty()
            || commands::is_shell_command(&name)
            || found.is_none() && commands::attached_command(program).is_some();
        let mut process = if cmd {
            let shell_path = child_shell
                .env
                .get("COMSPEC")
                .filter(|path| !path.is_empty());
            if let Some(path) = shell_path
                && self
                    .executable
                    .as_deref()
                    .is_some_and(|exe| exe.as_path() != Path::new(path))
            {
                let mut process = child_shell
                    .build_child_command(&child_shell.paths.resolve_path(path)?, streams)?;
                append_native_arguments(
                    &mut process,
                    crate::syntax::ArgumentTail::new(argument_tail),
                );
                process
            } else {
                let mut process = child_shell.build_shell_child_command(streams)?;
                append_cmd_arguments(&mut process, argument_tail);
                process
            }
        } else if internal || batch {
            let mut process = child_shell.build_shell_child_command(streams)?;
            if !name.is_empty() {
                if batch && request.background && request.wait {
                    process
                        .arg("/k")
                        .arg(reparse_start_batch(request.command).as_ref());
                } else {
                    process.arg("/c").arg(request.command);
                }
            } else if cfg!(unix) && !request.wait {
                process.stdin(Stdio::null());
            }
            process
        } else if let Some(path) = found {
            let mut process = child_shell.build_child_command(&path, streams)?;
            append_native_arguments(
                &mut process,
                crate::syntax::ArgumentTail::new(argument_tail),
            );
            process
        } else {
            streams.write_stderr_line(&format!("The system cannot find the file {name}."))?;
            return self.complete_with_status(if original_lookup { 9059 } else { 2 });
        };
        configure_start(&mut process, request.background, request.priority);
        let mut child = match process.spawn() {
            Ok(child) => child,
            Err(error) => {
                streams.write_stderr_line(&error.to_string())?;
                return self.complete_with_status(9020);
            }
        };
        if request.wait {
            // The child exit code updates ERRORLEVEL. A successful launch still
            // succeeds for && and ||, regardless of the child's exit status.
            self.set_errorlevel(child.wait()?.code().unwrap_or(130));
        } else {
            #[cfg(unix)]
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        self.succeed_preserving_errorlevel()
    }

    fn build_shell_child_command(&self, streams: &Streams) -> io::Result<Command> {
        let exe = self
            .executable
            .as_deref()
            .ok_or_else(|| io::Error::other("Cannot locate the Batchnix executable"))?;
        let mut process = self.build_child_command(exe, streams)?;
        // The shell child interprets the original logical PATH and drive mappings.
        if let Some(path) = self.env.get("PATH") {
            process.env("PATH", path);
        }
        #[cfg(unix)]
        for (drive, path) in self.paths.drive_mappings() {
            process
                .arg("--drive")
                .arg(format!("{drive}={}", path.display()));
        }
        // START may spawn a fresh interpreter in a different directory.
        // Pass the effective mappings without rereading configuration files.
        #[cfg(unix)]
        {
            process.arg("--no-config");
            for (name, target) in self.executable_mappings.iter() {
                process.arg("--exe").arg(format!("{name}={target}"));
            }
        }
        if !self.extensions {
            process.arg("/e:off");
        }
        process.arg("/q");
        Ok(process)
    }
}

fn reparse_start_batch(command: &str) -> Cow<'_, str> {
    if !command.starts_with('"') {
        return Cow::Borrowed(command);
    }
    let (program, tail) = split_first_raw_word(command);
    let program = strip_outer_quotes(program);
    let tail = unescape_carets(tail);
    if let Some((before, after)) = tail.rsplit_once('"') {
        // START adds a separator after the program and /K removes the outermost quotes.
        return Cow::Owned(format!("{program}\"  {before}{after}"));
    }
    if program.contains([' ', '\t']) && !program.contains(['&', '<', '>', '(', ')', '@', '^', '|'])
    {
        return Cow::Borrowed(command);
    }
    Cow::Owned(format!("{program} {tail}"))
}

// Windows lets each program parse its own quoted command line.
// Unix expects separate arguments, so we split and unquote them here.
pub(super) fn append_native_arguments(
    process: &mut Command,
    argument_tail: crate::syntax::ArgumentTail<'_>,
) {
    #[cfg(windows)]
    {
        if !argument_tail.source().is_empty() {
            crate::platform::process::raw_arguments(
                process,
                &crate::syntax::unescape_carets(argument_tail.source()),
            );
        }
    }
    #[cfg(unix)]
    process.args(argument_tail.decoded());
}

fn append_cmd_arguments(process: &mut Command, mut argument_tail: &str) {
    while !argument_tail.is_empty() {
        let (option, rest) = CmdSwitch::next_word(argument_tail);
        process.arg(option);
        if matches!(CmdSwitch::parse(option), Some(CmdSwitch::Command(_))) {
            // The child applies /S and the executable-name exception exactly once.
            process.arg(rest);
            return;
        }
        argument_tail = rest;
    }
}
