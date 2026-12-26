//! Observations of the actual executor, independent of batch file descriptors.

use std::fmt;
use std::io::{self, Write};

use super::Shell;

pub(super) enum Observation<'a> {
    Source(&'a str),
    Expanded(&'a str),
    Run(&'a str),
    Condition(bool),
    Branch(&'static str, bool),
    Status(i32, i32),
}

impl fmt::Display for Observation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(s) => write!(f, "source {s:?}"),
            Self::Expanded(s) => write!(f, "expanded {s:?}"),
            Self::Run(s) => write!(f, "run {s:?}"),
            Self::Condition(value) => write!(f, "if {value}"),
            Self::Branch(op, run) => write!(f, "branch {op} {}", if *run { "run" } else { "skip" }),
            Self::Status(code, level) => write!(f, "status={code} errorlevel={level}"),
        }
    }
}

impl Shell {
    #[inline]
    pub(super) fn observe(&mut self, event: Observation<'_>) {
        if self.tracing || self.debug.is_some() {
            self.report(event);
        }
    }

    #[cold]
    fn report(&mut self, event: Observation<'_>) {
        if self.tracing {
            self.write_trace(&event);
        }
        if let Some(debug) = &mut self.debug {
            debug.record(event);
        }
    }

    #[cold]
    fn write_trace(&self, event: &Observation<'_>) {
        // Lock for a whole record so pipeline stages cannot interleave lines.
        // A closed diagnostic stream must not change script status.
        let mut stderr = io::stderr().lock();
        if let Some(frame) = self.frames.last() {
            let _ = writeln!(
                stderr,
                "[trace] {}:{} {event}",
                frame.script.path, frame.start_line
            );
        } else {
            let _ = writeln!(stderr, "[trace] {event}");
        }
    }

    pub(super) fn trace_status(&mut self) {
        self.observe(Observation::Status(
            self.command_status(),
            self.errorlevel(),
        ));
    }
}
