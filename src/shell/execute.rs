//! Prepared-statement execution, stream routing, and pipelines.

use std::{
    borrow::Cow,
    fs::{File, OpenOptions},
    io::{self, Seek},
    path::PathBuf,
    sync::Arc,
};

use super::diagnostics::Observation;
use super::dispatch::ExpandedCommand;
use super::{ControlFlow, ExecutionResult, Shell, control};
use crate::debugger::Boundary;
#[cfg(test)]
use crate::shell::trace::{self, Event};
use crate::{
    io::{Stream, Streams},
    syntax::{self, Atom, Operation, Operator, PreparedStatement, Stage, Target},
};

#[derive(Default)]
enum ChainGate {
    #[default]
    Ready,
    SkipAndGroup,
}

impl ChainGate {
    fn allows(&mut self, operator: Operator, status: i32) -> bool {
        match operator {
            Operator::Success => matches!(self, Self::Ready) && status == 0,
            // In A || B && C, success of A skips the whole right-hand AND chain.
            // See shell.transitions.chain-status.
            Operator::Failure if status == 0 => {
                *self = Self::SkipAndGroup;
                false
            }
            _ => {
                *self = Self::Ready;
                true
            }
        }
    }
}

impl Shell {
    fn expand_source<'a>(&mut self, source: &'a str) -> Result<Cow<'a, str>, &'a str> {
        #[cfg(test)]
        trace::record(Event::Percent);
        self.observe(Observation::Source(source));
        let expanded = if self.debug.is_some() {
            self.debug_expand(source)?
        } else {
            self.expand_percent(source)?
        };
        if (self.tracing || self.debug.is_some()) && expanded != source {
            self.observe(Observation::Expanded(&expanded));
        }
        Ok(expanded)
    }

    #[cold]
    fn debug_expand<'a>(&mut self, source: &'a str) -> Result<Cow<'a, str>, &'a str> {
        let mut replacements = Vec::new();
        let expanded =
            self.expand_recording(source, |a, b, c, d| replacements.push((a, b, c, d)))?;
        if let Some(d) = &mut self.debug
            && let Some(map) = &mut d.map
        {
            Arc::make_mut(map).expanded(&expanded, &replacements);
        }
        Ok(expanded)
    }

    pub(crate) fn execute_interactive(
        &mut self,
        command: crate::platform::interrupt::CommandInterrupt<'_>,
        source: &str,
        streams: &mut Streams,
    ) -> ExecutionResult {
        let previous = std::mem::replace(&mut self.cancellation, command.observer());
        let result = self.execute_source(source, streams);
        self.cancellation = previous;
        if command.finish() {
            return self.interrupt_execution();
        }
        result
    }

    pub(crate) fn execute_source(
        &mut self,
        source: &str,
        streams: &mut Streams,
    ) -> ExecutionResult {
        if self.debug.is_some() {
            self.map_command(source);
        }
        match self.expand_source(source) {
            Ok(expanded) => self.execute_percent_expanded_source(&expanded, streams),
            Err(unexpected) => self.invalid_substitution(unexpected, streams),
        }
    }

    pub(super) fn execute_batch_line(
        &mut self,
        source: &str,
        streams: &mut Streams,
    ) -> ExecutionResult {
        let expanded = match self.expand_source(source) {
            Ok(expanded) => expanded,
            Err(unexpected) => return self.invalid_substitution(unexpected, streams),
        };
        let command = expanded.trim_start();
        self.echo_command(command, streams)?;
        self.execute_percent_expanded_source(command, streams)
    }

    pub(super) fn execute_loop_body(
        &mut self,
        body: &syntax::Body<'_>,
        streams: &mut Streams,
    ) -> ExecutionResult {
        if self.echo && !self.quiet && self.in_batch() {
            self.echo_command(&self.expand_for_variables(body.source()), streams)?;
        }
        self.execute_statement(body.statement(), streams)
    }

    fn echo_command(&self, command: &str, streams: &mut Streams) -> io::Result<()> {
        if self.echo && !self.quiet && !command.is_empty() && !command.starts_with(['@', ':']) {
            let command = syntax::batch_echo(command);
            streams.write_stdout_line("")?;
            for (index, line) in command.split('\n').enumerate() {
                if index == 0 {
                    streams.write_stdout_line(&format!("{}{line}", self.render_prompt()))?;
                } else {
                    streams.write_stdout_line(line)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn invalid_substitution(
        &mut self,
        unexpected: &str,
        streams: &mut Streams,
    ) -> ExecutionResult {
        streams.write_stderr_line(unexpected)?;
        streams.write_stderr_line(" was unexpected at this time.")?;
        streams.write_stderr_line("The syntax of the command is incorrect.")?;
        self.abort_on_syntax_error()
    }

    fn abort_on_syntax_error(&mut self) -> ExecutionResult {
        self.complete_with_status(255)?;
        Ok(if self.in_batch() {
            ControlFlow::ReturnFromBatch
        } else {
            ControlFlow::Continue
        })
    }

    /// The caller has already expanded %variables%. Wait until each command
    /// runs to substitute FOR variables and delayed values such as !name!.
    pub(crate) fn execute_percent_expanded_source(
        &mut self,
        source: &str,
        streams: &mut Streams,
    ) -> ExecutionResult {
        if let Some(error) = syntax::malformed_for(source) {
            match error {
                syntax::ForSyntaxError::UnexpectedOperator(operator) => {
                    streams
                        .write_stderr_line(&format!("{operator} was unexpected at this time."))?;
                }
                syntax::ForSyntaxError::UnclosedOptions => {
                    streams.write_stderr_line("The syntax of the command is incorrect.")?;
                }
            }
            return self.abort_on_syntax_error();
        }
        self.execute_statement(&PreparedStatement::new(source), streams)
    }

    pub(crate) fn execute_statement(
        &mut self,
        statement: &PreparedStatement<'_>,
        streams: &mut Streams,
    ) -> ExecutionResult {
        match statement {
            PreparedStatement::Single(atom) => {
                if self.cancellation().requested() {
                    return self.interrupt_execution();
                }
                let result = self.execute_atom(atom, streams, false);
                let flow = self.finish_atom(result, streams)?;
                self.trace_status();
                Ok(flow)
            }
            PreparedStatement::Chain(operations) => {
                let mut chain_gate = ChainGate::default();
                for (gate, operation) in operations {
                    if self.cancellation().requested() {
                        return self.interrupt_execution();
                    }
                    // Decide whether to run the command before expanding variables or
                    // opening files. A skipped `echo x >out` must leave the file untouched.
                    let allowed = chain_gate.allows(*gate, self.command_status());
                    #[cfg(test)]
                    trace::record(Event::Branch(allowed));
                    if (self.tracing || self.debug.is_some()) && *gate != Operator::Always {
                        let op = if *gate == Operator::Success {
                            "&&"
                        } else {
                            "||"
                        };
                        self.observe(Observation::Branch(op, allowed));
                    }
                    if !allowed {
                        continue;
                    }
                    let result = match operation {
                        Operation::Atom(atom) => self.execute_atom(atom, streams, false),
                        Operation::Pipeline(stages) => {
                            let first = || match &stages[0] {
                                Stage::Evaluate(atom) => atom.source(),
                                Stage::Restart { source, .. } => Some(*source),
                            };
                            if self.debug.is_some()
                                && let Some(text) = first()
                            {
                                self.debug_operation(text, Boundary::Pipeline, |shell| {
                                    shell.pipeline(stages, streams)
                                })
                            } else {
                                self.pipeline(stages, streams)
                            }
                        }
                    };
                    let flow = self.finish_atom(result, streams)?;
                    self.trace_status();
                    if !matches!(flow, ControlFlow::Continue) {
                        return Ok(flow);
                    }
                }
                Ok(ControlFlow::Continue)
            }
        }
    }

    fn finish_atom(&mut self, result: ExecutionResult, streams: &mut Streams) -> ExecutionResult {
        match result {
            Ok(flow) => Ok(flow),
            Err(error) => {
                if error.kind() != io::ErrorKind::BrokenPipe {
                    streams.write_stderr_line(&error.to_string())?;
                }
                self.complete_with_status(1)
            }
        }
    }

    pub(crate) fn interrupt_execution(&mut self) -> ExecutionResult {
        self.complete_with_status(130)?;
        Ok(ControlFlow::Interrupted)
    }

    fn pipeline(&mut self, pipeline_stages: &[Stage<'_>], streams: &Streams) -> ExecutionResult {
        let stage_streams = connect_pipeline(pipeline_stages.len(), streams)?;
        #[cfg(test)]
        for (index, stage) in pipeline_stages.iter().enumerate() {
            if matches!(stage, Stage::Restart { .. }) {
                trace::record(Event::PipelineRestart(index));
            }
        }
        // Start every command before waiting for any to finish. Otherwise
        // a writer can fill its pipe and block before its reader starts.
        // The last command sets the pipeline's exit status.
        let code = std::thread::scope(|scope| {
            let handles: Vec<_> = stage_streams
                .into_iter()
                .zip(pipeline_stages)
                .enumerate()
                .map(|(index, (mut streams, stage))| {
                    let mut child = self.pipeline_child(stage);
                    if let Some(d) = &mut child.debug {
                        d.fork_worker(format!("pipeline {}", index + 1));
                    }
                    scope.spawn(move || child.run_pipeline_stage(stage, &mut streams))
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap_or(1))
                .last()
                .unwrap_or(0)
        });
        if self.cancellation().requested() {
            return self.interrupt_execution();
        }
        self.complete_with_status(code)
    }

    fn run_pipeline_stage(&mut self, stage: &Stage<'_>, streams: &mut Streams) -> i32 {
        if self.cancellation().requested() {
            return 130;
        }
        let result = match stage {
            Stage::Evaluate(atom) => self.execute_atom(atom, streams, true),
            Stage::Restart { source, end, text } => match Stage::restart(source, *end, text) {
                Some(restarted) => {
                    if self.debug.is_some() {
                        self.debug_restart(source, *end, restarted);
                    }
                    self.execute_atom(&Atom::new(restarted), streams, false)
                }
                None => self.complete_with_status(1),
            },
        };
        if self.finish_atom(result, streams).is_err() {
            return 1;
        }
        self.command_status()
    }

    fn pipeline_child(&self, stage: &Stage<'_>) -> Self {
        // CMD reparses a parenthesized command in a pipe with delayed expansion off.
        Self {
            delayed: self.delayed && !matches!(stage, Stage::Restart { .. }),
            ..self.child_inheriting_batch_context()
        }
    }

    fn execute_atom(
        &mut self,
        atom: &Atom<'_>,
        streams: &mut Streams,
        pipe: bool,
    ) -> ExecutionResult {
        if self.debug.is_some()
            && let Some(source) = atom.source()
            && !matches!(atom,Atom::Group(g) if g.redirects.is_empty())
        {
            let boundary = if matches!(atom, Atom::If(..) | Atom::For(..)) {
                Boundary::Control
            } else {
                Boundary::Statement
            };
            return self.debug_operation(source, boundary, |shell| {
                let result = shell.run_atom(atom, streams, pipe);
                // Report failures from opening a redirect at this operation,
                // before the enclosing chain can run its recovery branch.
                shell.finish_atom(result, streams)
            });
        }
        self.run_atom(atom, streams, pipe)
    }

    fn run_atom(&mut self, atom: &Atom<'_>, streams: &mut Streams, pipe: bool) -> ExecutionResult {
        match atom {
            Atom::Empty => self.succeed_preserving_errorlevel(),
            Atom::Error(_, error) => Err(io::Error::other(*error)),
            Atom::Command(command) => {
                let expanded = self.expand_for_dispatch(command, pipe);
                if self.debug.is_some() && !self.debug_dispatch(command, &expanded.0) {
                    return self.interrupt_execution();
                }
                self.dispatch(expanded, streams)
            }
            Atom::Redirected(node) => {
                let command = self.expand_for_dispatch(&node.command, pipe);
                if self.debug.is_some() && !self.debug_dispatch(node.source, &command.0) {
                    return self.interrupt_execution();
                }
                let mut redirected = self.apply_redirections(streams, &node.redirects)?;
                let result = self.dispatch(command, &mut redirected);
                self.finish_atom(result, &mut redirected)
            }
            Atom::Group(group) => {
                if group.redirects.is_empty() {
                    self.execute_statement(group.body.statement(), streams)
                } else {
                    let mut redirected = self.apply_redirections(streams, &group.redirects)?;
                    self.execute_statement(group.body.statement(), &mut redirected)
                }
            }
            Atom::If(_, command) => control::conditional(self, command, streams),
            Atom::For(_, command) => control::loop_command(self, command, streams),
        }
    }

    fn expand_for_dispatch<'a>(&self, command: &'a str, pipe: bool) -> ExpandedCommand<'a> {
        #[cfg(test)]
        trace::record(Event::ForVariables);
        let variables = self.expand_for_variables(command);
        #[cfg(test)]
        trace::record(Event::Delayed);
        ExpandedCommand(match self.expand_delayed_for_dispatch(&variables, pipe) {
            Cow::Borrowed(_) => variables,
            Cow::Owned(expanded) => Cow::Owned(expanded),
        })
    }

    fn apply_redirections(
        &self,
        streams: &Streams,
        redirections: &[syntax::Redirect<'_>],
    ) -> io::Result<Streams> {
        let mut streams = streams.clone();
        for redirection in redirections {
            #[cfg(test)]
            trace::record(Event::Redirect(redirection.fd));
            let stream = match &redirection.target {
                // In `2>&1 >out`, stderr keeps the original stdout destination.
                // Only stdout goes to the file.
                Target::Duplicate(fd) => streams.stream_for_descriptor(*fd)?.clone(),
                Target::Read(name) => self.open_redirection(name, File::open)?,
                Target::Write(name, append) => self.open_redirection(name, |path| {
                    let file = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .append(*append)
                        .truncate(!append)
                        .open(&path)?;
                    #[cfg(unix)]
                    crate::platform::metadata::mark_written(&path);
                    Ok(file)
                })?,
            };
            streams.redirect(redirection.fd, stream)?;
        }
        Ok(streams)
    }

    fn open_redirection(
        &self,
        name: &str,
        open: impl FnOnce(PathBuf) -> io::Result<File>,
    ) -> io::Result<Stream> {
        let with_for_variables = self.expand_for_variables(name);
        let name = self.expand_delayed(&with_for_variables);
        if name.eq_ignore_ascii_case("nul") {
            return Ok(Stream::Null);
        }
        if name.is_empty() {
            return Err(io::Error::other(
                "The system cannot find the path specified.",
            ));
        }
        open(self.paths.resolve_path(&name)?).map(Stream::file)
    }

    pub(crate) fn capture_command_stdout(
        &self,
        text: &str,
        streams: &Streams,
    ) -> io::Result<tempfile::SpooledTempFile> {
        let (mut reader, writer) = std::io::pipe()?;
        let mut streams = Streams::new([
            Stream::Null,
            Stream::Writer(Arc::new(writer)),
            streams.stderr().clone(),
        ]);
        let mut child = Self {
            delayed: false,
            ..self.detached_child()
        };
        if let Some(d) = &mut child.debug {
            d.fork_worker("FOR /F capture".into());
        }
        std::thread::scope(|scope| {
            let worker = scope.spawn(move || child.execute_source(text, &mut streams));
            let mut output = tempfile::spooled_tempfile(1024 * 1024);
            // Read while the child runs so it can't block on a full pipe.
            let read = io::copy(&mut reader, &mut output);
            // If reading failed, close our end so the writer can exit.
            drop(reader);
            worker
                .join()
                .map_err(|_| io::Error::other("Command capture failed"))??;
            read?;
            output.rewind()?;
            Ok(output)
        })
    }
}

fn connect_pipeline(count: usize, streams: &Streams) -> io::Result<Vec<Streams>> {
    // Only the command writing to a pipe should keep its write end open.
    // If the parent kept a copy, the reader could wait forever for EOF.
    let mut stage_streams = streams.clone();
    // Stock CMD runs pipeline stages without the parent's output startup switches.
    stage_streams.output_encoding = crate::io::OutputEncoding::Default;
    let mut stages = vec![stage_streams; count];
    for index in 1..count {
        let (reader, writer) = std::io::pipe()?;
        *stages[index - 1].stdout_mut() = Stream::Writer(Arc::new(writer));
        *stages[index].stdin_mut() = Stream::Reader(Arc::new(reader));
    }
    Ok(stages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_loop_reuses_its_body_and_orders_late_expansion_before_redirects() {
        let mut shell = Shell::new().unwrap();
        let mut streams = Streams::new([Stream::Null, Stream::Null, Stream::Null]);
        let command = "for /l %i in (1,1,3) do (echo %i >nul 2>&1)";
        let events = trace::capture(|| {
            assert!(matches!(
                shell
                    .execute_percent_expanded_source(command, &mut streams)
                    .unwrap(),
                ControlFlow::Continue
            ));
        });
        let group = "(echo %i >nul 2>&1)";
        let echo = "echo %i >nul 2>&1";
        let mut expected = vec![
            Event::Prepared(0..command.len()),
            Event::Prepared(0..group.len()),
            Event::Prepared(0..echo.len()),
        ];
        for _ in 0..3 {
            expected.extend([
                Event::ForVariables,
                Event::Delayed,
                Event::Redirect(1),
                Event::Redirect(2),
            ]);
        }
        assert_eq!(events, expected);
    }

    #[test]
    fn reparsing_and_skipping_are_explicit() {
        let mut shell = Shell::new().unwrap();
        let mut streams = Streams::new([Stream::Null, Stream::Null, Stream::Null]);
        let events = trace::capture(|| {
            shell
                .execute_source("echo a || (echo skipped) | more", &mut streams)
                .unwrap();
            shell
                .execute_source("(call echo b) | more", &mut streams)
                .unwrap();
            shell.execute_source("call echo c", &mut streams).unwrap();
        });
        assert_eq!(events.first(), Some(&Event::Percent));
        assert!(events.contains(&Event::Branch(false)));
        assert_eq!(
            events
                .iter()
                .filter(|event| **event == Event::PipelineRestart(0))
                .count(),
            1
        );
        assert!(events.contains(&Event::CallReparse));
    }
}
