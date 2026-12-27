//! Batch script loading, subroutine frames, and physical-line execution.

use std::{collections::BTreeMap, fs, io, ops::Range, path::Path, sync::Arc};

use super::{ControlFlow, ExecutionResult, Shell, is_batch};
#[cfg(test)]
use crate::shell::trace::{self, Event};
use crate::{io::Streams, syntax};

impl Shell {
    pub(crate) fn call(&mut self, argument_tail: &str, streams: &mut Streams) -> ExecutionResult {
        #[cfg(test)]
        trace::record(Event::CallReparse);
        // On the second parse an escaped separator would turn CALL's
        // single command into a chain or a pipe. CMD discards that call.
        if syntax::argument_chars(argument_tail, true)
            .any(|(_, item)| matches!(item, syntax::ArgumentChar::Escaped('&' | '|')))
        {
            return self.succeed_preserving_errorlevel();
        }
        // CMD expands %variables% once when it reads the line and again for
        // CALL. Run the result directly so we don't expand it a third time.
        // CALL doubles literal carets before parsing again. Inside quotes
        // both copies survive. Outside quotes the second pass consumes one.
        let mut quoted = false;
        let mut escaped = false;
        let mut doubled = String::new();
        let mut start = 0;
        for (index, ch) in argument_tail.char_indices() {
            if escaped {
                escaped = false;
            } else if ch == '"' {
                quoted = !quoted;
            } else if ch == '^' {
                if quoted {
                    doubled.push_str(&argument_tail[start..=index]);
                    doubled.push('^');
                    start = index + 1;
                } else {
                    escaped = true;
                }
            }
        }
        let argument_tail = if start == 0 {
            argument_tail
        } else {
            doubled.push_str(&argument_tail[start..]);
            &doubled
        };
        let reparsed = match self.expand_percent(argument_tail) {
            Ok(expanded) => expanded,
            Err(unexpected) => {
                streams.write_stderr_line(&format!("{unexpected} was unexpected at this time."))?;
                return self.complete_with_status(1);
            }
        };
        let (head, rest) = syntax::split_batch_word(&reparsed);
        let rest = rest.trim_start();
        if let Some(label) = head.strip_prefix(':') {
            if !self.extensions {
                return self.complete_with_status(1);
            }
            let Some(frame) = self.frames.last() else {
                return self.complete_with_status(1);
            };
            let script = Arc::clone(&frame.script);
            let folded_label = label.to_uppercase();
            let Some(line) = script
                .labels
                .get(&folded_label)
                .and_then(|hits| hits.first())
                .copied()
            else {
                return Err(std::io::Error::other(format!(
                    "The system cannot find the batch label specified - {label}"
                )));
            };
            let arg0 = frame.arguments.first().cloned().unwrap_or_default();
            let flow = self.execute_in_batch_frame(script, &arg0, rest, line, streams)?;
            return self.finish_call(flow);
        }
        let name = syntax::decode_command_name(head);
        if let Some(path) = self.find_program(&name).filter(|p| is_batch(p)) {
            let flow = self.execute_batch_script(&path, head, rest, streams)?;
            return self.finish_call(flow);
        }
        // CALL repeats percent expansion. A literal ! that survived the
        // caller's delayed expansion must not be expanded a second time.
        let flow = match syntax::PreparedStatement::new(&reparsed) {
            syntax::PreparedStatement::Single(syntax::Atom::Command(command)) => {
                let command = self.expand_for_variables(command);
                if self.debug.is_some() && !self.debug_dispatch(argument_tail, &command) {
                    return self.interrupt_execution();
                }
                self.dispatch(super::dispatch::ExpandedCommand(command), streams)?
            }
            syntax::PreparedStatement::Chain(_) => return self.succeed_preserving_errorlevel(),
            statement => self.execute_statement(&statement, streams)?,
        };
        let name = syntax::decode_command_name(syntax::split_first_raw_word(&reparsed).0);
        if is_batch(Path::new(name.as_ref())) && self.command_status() == 9009 {
            return self.complete_with_status(1);
        }
        Ok(flow)
    }

    pub(crate) fn shift(&mut self, argument_tail: &str) -> ExecutionResult {
        let index = if argument_tail.is_empty() {
            0
        } else {
            if !self.extensions {
                return self.complete_with_status(1);
            }
            argument_tail
                .trim()
                .strip_prefix('/')
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| *n <= 8)
                .ok_or_else(|| io::Error::other("Invalid parameter to SHIFT command"))?
        };
        if let Some(frame) = self.frames.last_mut()
            && index < frame.arguments.len()
        {
            frame.arguments.remove(index);
            frame.shifts += 1;
        }
        self.succeed_preserving_errorlevel()
    }

    pub(crate) fn execute_batch_script(
        &mut self,
        path: &Path,
        arg0: &str,
        argument_tail: &str,
        streams: &mut Streams,
    ) -> ExecutionResult {
        let script = self.load_script(path)?;
        self.execute_in_batch_frame(script, arg0, argument_tail, 0, streams)
    }

    pub(super) fn invoke_batch(
        &mut self,
        path: &Path,
        arg0: &str,
        tail: &str,
        streams: &mut Streams,
    ) -> ExecutionResult {
        // A pipeline stage or FORFILES can see the caller's batch arguments,
        // but it has no loop running those scripts. Start its own loop here.
        if self.frames.len() == self.inherited_frames {
            return self.execute_batch_script(path, arg0, tail, streams);
        }
        let script = self.load_script(path)?;
        let frame = self.frames.last_mut().unwrap();
        *frame = BatchFrame::new(script, arg0, tail, 0, frame.scope_depth_at_entry);
        // Without CALL, the new script takes over. Stop the current command
        // and pass its redirections along to the new script.
        Ok(ControlFlow::Chain(Box::new(streams.clone())))
    }

    fn load_script(&self, path: &Path) -> io::Result<Arc<Script>> {
        let bytes = fs::read(path)?;
        let source = if let Some(encoding) = self
            .env
            .get("BATCHNIX_ENCODING")
            .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
        {
            encoding.decode(&bytes).0
        } else {
            String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
        };
        let source = source.into_owned();
        drop(bytes);
        let mut lines = Vec::new();
        let mut labels = BTreeMap::<_, Vec<_>>::new();
        // Keep one copy of the script text. Store the start and end of each
        // line and point each label at the next line to execute.
        for (idx, line) in source.lines().enumerate() {
            let start = line.as_ptr().addr() - source.as_ptr().addr();
            lines.push(start..start + line.len());
            if let Some(label) = line
                .trim_start()
                .strip_prefix(':')
                .filter(|label| !label.starts_with(':'))
            {
                let (label, _) = syntax::split_first_raw_word(label);
                labels
                    .entry(label.to_uppercase())
                    .or_default()
                    .push(idx + 1);
            }
        }
        Ok(Arc::new(Script {
            debug_source: self.debug.as_ref().map(|d| {
                let file = crate::syntax::location::Source::new(
                    self.paths.display_path(path),
                    Some(crate::filesystem::ScriptPath::new(path)),
                    source.clone(),
                );
                d.loaded(file.clone());
                file
            }),
            path: self.paths.display_path(path),
            source,
            lines,
            labels,
            cmd: path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd")),
        }))
    }

    fn finish_call(&mut self, flow: ControlFlow) -> ExecutionResult {
        if matches!(flow, ControlFlow::Continue) {
            // In `CALL :work && echo ok`, CMD tests the ERRORLEVEL left by
            // :work. A successful final command can leave an earlier error intact.
            self.set_command_status(self.errorlevel());
        }
        Ok(flow)
    }

    fn execute_in_batch_frame(
        &mut self,
        script: Arc<Script>,
        arg0: &str,
        argument_tail: &str,
        line: usize,
        streams: &mut Streams,
    ) -> ExecutionResult {
        if self.frames.len() >= 64 {
            return Err(std::io::Error::other("Too many nested batch calls"));
        }
        let scope_depth_at_entry = self.env.scope_depth();
        self.frames.push(BatchFrame::new(
            script,
            arg0,
            argument_tail,
            line,
            scope_depth_at_entry,
        ));
        let nested = if let Some(d) = &mut self.debug
            && let Some(loc) = d.current.clone()
        {
            d.callers.push(loc);
            true
        } else {
            false
        };
        let result = self.execute_batch_frame(streams);
        if nested && let Some(d) = &mut self.debug {
            d.current = d.callers.pop();
        }
        // A script can return without matching every SETLOCAL with ENDLOCAL.
        // Undo its outstanding changes even if the script failed.
        self.unwind_scopes(scope_depth_at_entry);
        self.frames.pop();
        result.map(|flow| {
            if matches!(flow, ControlFlow::ExitShell | ControlFlow::Interrupted) {
                flow
            } else {
                ControlFlow::Continue
            }
        })
    }

    fn execute_batch_frame(&mut self, streams: &mut Streams) -> ExecutionResult {
        let mut script = Arc::clone(&self.frames.last().unwrap().script);
        let mut streams = streams.clone();
        loop {
            let frame = self.frames.last_mut().unwrap();
            let Some(line) = script.line(frame.next_line_index) else {
                return Ok(ControlFlow::Continue);
            };
            frame.next_line_index += 1;
            frame.start_line = frame.next_line_index;
            if line.trim().is_empty() || line.trim_start().starts_with(':') {
                continue;
            }
            let mut source = std::borrow::Cow::Borrowed(line);
            let mut read = || {
                let line = script.line(frame.next_line_index);
                frame.next_line_index += usize::from(line.is_some());
                Ok(line)
            };
            if let (Some(debug), Some(file)) = (&mut self.debug, &script.debug_source) {
                let mut offsets = Vec::new();
                syntax::read_mapped(&mut source, read, |offset| offsets.push(offset))?;
                debug.map = Some(Arc::new(crate::syntax::location::SourceMap::new(
                    file.clone(),
                    frame.start_line,
                    &source,
                    &offsets,
                )));
            } else {
                syntax::read_continuations(&mut source, &mut read)?;
            }
            match self.execute_batch_line(&source, &mut streams)? {
                ControlFlow::Chain(next) => {
                    streams = *next;
                    script = Arc::clone(&self.frames.last().unwrap().script);
                }
                ControlFlow::Continue => {}
                ControlFlow::ReturnFromBatch => return Ok(ControlFlow::Continue),
                flow @ (ControlFlow::ExitShell | ControlFlow::Interrupted) => return Ok(flow),
                ControlFlow::JumpToLabel(target) => {
                    let frame = self.frames.last_mut().unwrap();
                    let label = target.trim_start_matches(':').to_uppercase();
                    if label == "EOF" && target.starts_with(':') && self.extensions {
                        return Ok(ControlFlow::Continue);
                    }
                    // GOTO searches forward from the current frame position and wraps around.
                    // CALL :label starts at the first copy of the label instead.
                    let index = frame.script.labels.get(&label).and_then(|hits| {
                        hits.get(hits.partition_point(|&idx| idx <= frame.next_line_index))
                            .or_else(|| hits.first())
                    });
                    if let Some(&index) = index {
                        frame.next_line_index = index;
                    } else {
                        streams.write_stderr_line(&format!(
                            "The system cannot find the batch label specified - {target}"
                        ))?;
                        return self.complete_with_status(1);
                    }
                }
            }
        }
    }

    pub(crate) fn in_cmd_script(&self) -> bool {
        self.frames.last().is_some_and(|frame| frame.script.cmd)
    }
}

#[derive(Clone)]
pub(super) struct BatchFrame {
    pub(super) script: Arc<Script>,
    pub(super) arguments: Vec<String>,
    pub(super) raw_argument_tail: String,
    pub(super) shifts: usize,
    next_line_index: usize,
    // Keep the first physical line while continuations advance the cursor.
    pub(super) start_line: usize,
    pub(super) scope_depth_at_entry: usize,
}

impl BatchFrame {
    fn new(
        script: Arc<Script>,
        arg0: &str,
        argument_tail: &str,
        line: usize,
        scope_depth_at_entry: usize,
    ) -> Self {
        let argument_tail = syntax::unescape_carets(argument_tail);
        let mut arguments = vec![arg0.into()];
        arguments.extend(parse_batch_arguments(&argument_tail));
        Self {
            script,
            arguments,
            raw_argument_tail: argument_tail.trim_end_matches([' ', '\t']).into(),
            shifts: 0,
            next_line_index: line,
            start_line: line + 1,
            scope_depth_at_entry,
        }
    }
}

pub(super) struct Script {
    pub(super) path: String,
    debug_source: Option<Arc<crate::syntax::location::Source>>,
    source: String,
    lines: Vec<Range<usize>>,
    labels: BTreeMap<String, Vec<usize>>,
    cmd: bool,
}

impl Script {
    fn line(&self, index: usize) -> Option<&str> {
        Some(&self.source[self.lines.get(index)?.clone()])
    }
}

fn parse_batch_arguments(mut argument_tail: &str) -> Vec<String> {
    let mut output = Vec::new();
    loop {
        let (arg, rest) = syntax::split_batch_word(argument_tail);
        if arg.is_empty() {
            break;
        }
        output.push(arg.into());
        argument_tail = rest;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::ExpansionModes;
    use std::io::Read;

    #[test]
    fn child_contexts_share_values_and_keep_scope_journals_private() -> io::Result<()> {
        const KEY: &str = "BATCHNIX_TEST_CHILD_CONTEXT";
        let mut shell = Shell::new()?;
        shell.env.insert(KEY.into(), "outer".into());
        shell.begin_scope(ExpansionModes {
            extensions: true,
            delayed: true,
        })?;
        shell.env.insert(KEY.into(), "inner".into());
        shell.for_variables.insert('i', "item".into());
        shell.set_errorlevel(7);
        shell.set_command_status(3);
        shell.frames.push(BatchFrame {
            shifts: 0,
            script: Arc::new(Script {
                debug_source: None,
                path: "context.cmd".into(),
                source: String::new(),
                lines: Vec::new(),
                labels: BTreeMap::new(),
                cmd: true,
            }),
            arguments: vec!["context.cmd".into(), "argument".into()],
            raw_argument_tail: "argument".into(),
            next_line_index: 0,
            start_line: 1,
            scope_depth_at_entry: 0,
        });

        let mut inherited = shell.child_inheriting_batch_context();
        assert_eq!(inherited.frames[0].arguments[1], "argument");
        assert!(inherited.delayed);
        assert_eq!(inherited.command_status(), 3);
        assert_eq!(inherited.errorlevel(), 7);
        assert_eq!(inherited.for_variables[&'i'], "item");
        inherited.env.insert(KEY.into(), "child".into());
        inherited.restore()?;
        assert_eq!(inherited.env.get(KEY).map(String::as_str), Some("outer"));
        assert_eq!(shell.env.get(KEY).map(String::as_str), Some("inner"));
        assert_eq!(shell.env.scope_depth(), 1);

        let mut detached = shell.detached_child();
        assert!(detached.frames.is_empty());
        assert_eq!(detached.env.scope_depth(), 0);
        assert!(detached.delayed);
        assert_eq!(detached.for_variables[&'i'], "item");
        assert_eq!(detached.errorlevel(), 7);
        assert_eq!(detached.command_status(), 3);
        assert_eq!(detached.env.get(KEY).map(String::as_str), Some("inner"));
        detached.restore()?;
        assert_eq!(detached.env.get(KEY).map(String::as_str), Some("inner"));

        let mut captured = String::new();
        shell
            .capture_command_stdout(
                "echo [%BATCHNIX_TEST_CHILD_CONTEXT%-!BATCHNIX_TEST_CHILD_CONTEXT!]",
                &Streams::default(),
            )?
            .read_to_string(&mut captured)?;
        assert_eq!(captured, "[inner-!BATCHNIX_TEST_CHILD_CONTEXT!]\r\n");
        assert!(shell.delayed);
        Ok(())
    }
}
