//! Optional interpreter diagnostics, independent of batch file descriptors.

use std::fmt;
use std::io::{self, Write};

use super::Shell;

impl Shell {
    #[inline]
    pub(super) fn trace_event(&self, event: fmt::Arguments<'_>) {
        if self.tracing {
            self.write_trace(event);
        }
    }

    #[cold]
    fn write_trace(&self, event: fmt::Arguments<'_>) {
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

    pub(super) fn trace_status(&self) {
        self.trace_event(format_args!(
            "status={} errorlevel={}",
            self.command_status(),
            self.errorlevel()
        ));
    }
}
