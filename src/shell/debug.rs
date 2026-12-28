//! Narrow access to live interpreter state while an execution thread is stopped.

use std::io::{self, Read, Seek};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use super::{ControlFlow, ExecutionResult, Shell, control};
use crate::debugger::{Debugger, Frame, Snapshot};
use crate::io::{Stream, Streams};
use crate::platform::interrupt::Cancellation;
use crate::syntax::location::{Source, SourceMap};
use crate::syntax::{self, Condition, PreparedIf};

impl Shell {
    // A terminal or DAP session can terminate while a foreground program
    // is running. Reap the child we launched, leaving START processes alone.
    pub(super) fn debug_wait(
        &self,
        process: &mut std::process::Command,
    ) -> io::Result<std::process::ExitStatus> {
        let mut child = process.spawn()?;
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if self.cancellation().requested() {
                let _ = child.kill();
                return child.wait();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    pub(crate) fn debug_startup_environment(&mut self) {
        self.startup_env = self.env.fork();
    }

    pub(crate) fn attach(&mut self, debug: Debugger, cancellation: Cancellation<'static>) {
        self.debug = Some(Box::new(debug));
        self.cancellation = cancellation;
    }

    pub(super) fn map_command(&mut self, text: &str) {
        if let Some(d) = &mut self.debug {
            let file = Source::new("<command>".into(), None, text.into());
            d.loaded(file.clone());
            d.map = Some(Arc::new(SourceMap::new(file, 1, text, &[])));
        }
    }

    #[cold]
    pub(super) fn debug_dispatch(&mut self, source: &str, command: &str) -> bool {
        let mut debug = self.debug.take().unwrap();
        debug.dispatch(self, source, command);
        self.debug = Some(debug);
        !self.cancellation().requested()
    }

    #[cold]
    pub(super) fn debug_operation(
        &mut self,
        source: &str,
        boundary: crate::debugger::Boundary,
        execute: impl FnOnce(&mut Shell) -> ExecutionResult,
    ) -> ExecutionResult {
        let mut debug = self.debug.take().unwrap();
        let parent = debug.current.clone();
        // A nested operation has its own expansion, even on the same line.
        let parent_ready = debug.ready.take();
        let map = debug.map.clone();
        debug.enter(self, source, boundary);
        self.debug = Some(debug);
        let result = if self.cancellation().requested() {
            self.interrupt_execution()
        } else {
            execute(self)
        };
        let mut debug = self.debug.take().unwrap();
        debug.map = map;
        debug.leave(self, source, result.is_ok());
        debug.current = parent;
        debug.ready = parent_ready;
        self.debug = Some(debug);
        result
    }

    pub(super) fn debug_restart(&mut self, source: &str, end: usize, restarted: &str) {
        if let Some(d) = &mut self.debug
            && let Some(map) = &d.map
        {
            // The restart inserts new separators. Use the same scanner to
            // associate its copied slices with their physical source lines.
            let mut parts = Vec::new();
            syntax::restart_mapped(source, end, |at, s| parts.push((at, s)));
            d.map = map.restarted(source, restarted, &parts).map(Arc::new);
        }
    }

    pub(crate) fn debug_snapshot(&self, d: &Debugger) -> Snapshot {
        let mut view = Snapshot::default();
        for (i, loc) in d.current.iter().chain(d.callers.iter().rev()).enumerate() {
            let frame = self.frames.iter().rev().nth(i);
            view.stack.push(Frame {
                location: loc.clone(),
                args: frame.map(|f| f.arguments.clone()).unwrap_or_default(),
                tail: frame
                    .map(|f| f.raw_argument_tail.clone())
                    .unwrap_or_default(),
                shifts: frame.map_or(0, |f| f.shifts),
            });
        }
        view.env = self
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        view.bindings = self
            .for_variables
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        for (name, value) in [
            ("status", self.command_status().to_string()),
            ("ERRORLEVEL", self.errorlevel().to_string()),
            ("CD", self.paths.display_working_dir()),
            ("SETLOCAL", self.env.scope_depth().to_string()),
            ("delayed", self.delayed.to_string()),
            ("extensions", self.extensions.to_string()),
            ("echo", self.echo.to_string()),
            ("codepage", self.active_page().to_string()),
        ] {
            view.state.insert(name.into(), value);
        }
        for (id, root) in self.paths.drive_mappings() {
            view.state
                .insert(format!("drive {id}:"), root.display().to_string());
        }
        for (i, path) in self.directory_stack.iter().rev().enumerate() {
            view.state
                .insert(format!("PUSHD {i}"), path.display_working_dir());
        }
        view
    }

    pub(crate) fn debug_set(&mut self, name: String, value: String) -> io::Result<String> {
        if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
            return Err(io::Error::other("Invalid environment entry"));
        }
        if value.is_empty() {
            self.env.remove(&name);
        } else {
            self.env.insert(name, value);
        }
        Ok(String::new())
    }

    pub(crate) fn debug_eval(&mut self, text: &str, live: bool) -> io::Result<String> {
        // Evaluate with a private descriptor table and no inherited local
        // scopes. A GOTO, SHIFT or unmatched ENDLOCAL cannot escape into
        // the suspended script. Files and external processes are real.
        let mut child = self.child(self.env.fork(), self.frames.clone());
        child.debug = None;
        child.tracing = false;
        child.console_code_page = Arc::new(AtomicU16::new(
            self.console_code_page.load(Ordering::Relaxed),
        ));
        for f in &mut child.frames {
            f.scope_depth_at_entry = 0;
        }
        let mut buffer = tempfile::tempfile()?;
        let out = Stream::file(buffer.try_clone()?);
        let mut streams = Streams::new([Stream::Null, out.clone(), out]);
        let flow = child.execute_source(text, &mut streams)?;
        if live && matches!(flow, ControlFlow::Continue) {
            child.unwind_scopes(0);
            // Apply only actual differences through the live SETLOCAL journal.
            let removed: Vec<_> = self
                .env
                .iter()
                .filter(|(k, _)| child.env.get(k).is_none())
                .map(|(k, _)| k.clone())
                .collect();
            for name in removed {
                self.env.remove(&name);
            }
            for (key, val) in child.env.iter() {
                if self.env.get(key) != Some(val) {
                    self.env.insert(key.clone(), val.clone());
                }
            }
            self.paths = child.paths;
            self.directory_stack = child.directory_stack;
            self.status = child.status;
        }
        buffer.rewind()?;
        let mut bytes = Vec::new();
        buffer.take(1024 * 1024).read_to_end(&mut bytes)?;
        let mut output = String::from_utf8_lossy(&bytes).into_owned();
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&format!(
            "status={} errorlevel={}",
            child.status.command, child.status.errorlevel
        ));
        if live && !matches!(flow, ControlFlow::Continue) {
            output.push_str(" (control flow contained, no state applied)");
        }
        Ok(output)
    }

    fn debug_operand(&self, token: &str) -> String {
        if let Some(name) = token
            .strip_prefix('%')
            .and_then(|s| s.strip_suffix('%'))
            .or_else(|| token.strip_prefix('!').and_then(|s| s.strip_suffix('!')))
        {
            return self.lookup_variable(name).unwrap_or_default().into_owned();
        }
        if let Some(key) = token.strip_prefix("%%").or_else(|| token.strip_prefix('%'))
            && key.chars().count() == 1
        {
            let ch = key.chars().next().unwrap();
            if let Some(n) = ch.to_digit(10)
                && let Some(frame) = self.frames.last()
            {
                return frame.arguments.get(n as usize).cloned().unwrap_or_default();
            }
            return self.for_variables.get(&ch).cloned().unwrap_or_default();
        }
        token.into()
    }

    // Parse operands before substitution. A variable containing CMD syntax
    // must remain data, even when used in a condition or a log message.
    pub(crate) fn debug_condition(&self, test: &str) -> io::Result<bool> {
        let input = format!("{test} #");
        let syntax = PreparedIf::new(&input);
        let bad = || io::Error::other("Expected DEFINED name, ERRORLEVEL n or a comparison");
        let result = if let Some((op, value, branch)) = syntax.unary {
            if branch.then.source().trim() != "#" {
                return Err(bad());
            }
            match op {
                Condition::Defined => self.lookup_variable(value).is_some(),
                Condition::Errorlevel => self.errorlevel() >= value.parse().map_err(|_| bad())?,
                _ => return Err(bad()),
            }
        } else if let Some((left, op, right, branch)) = syntax.comparison {
            if branch.then.source().trim() != "#" {
                return Err(bad());
            }
            let expand = |s: &str| self.debug_operand(s.trim_matches('"'));
            control::compare(expand(left), op, expand(right), syntax.ignore_case)?
        } else {
            return Err(bad());
        };
        Ok(result != syntax.negate)
    }

    pub(crate) fn debug_message(&self, mut text: &str) -> String {
        let mut out = String::new();
        while let Some((before, rest)) = text.split_once('{')
            && let Some((key, tail)) = rest.split_once('}')
        {
            out.push_str(before);
            if key.starts_with('%') {
                out.push_str(&self.debug_operand(key));
            } else if let Some(value) = self.lookup_variable(key) {
                out.push_str(&value);
            }
            text = tail;
        }
        out.push_str(text);
        out
    }
}
