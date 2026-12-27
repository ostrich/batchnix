//! Keep source references stable when a batch file calls itself or is edited.

use std::io;
use std::sync::Arc;

use serde_json::{Value, json};

use super::{Adapter, Controller, Id, Target, event};
use crate::debugger::breakpoints::same_file;
use crate::filesystem::ScriptPath;
use crate::syntax::location::Source;

#[derive(Default)]
pub(super) struct Sources {
    // A DAP sourceReference is an index into this array plus one. Keep the
    // load order separate so reloading an older revision never renumbers it.
    files: Vec<Arc<Source>>,
    recent: Vec<usize>,
}

impl Sources {
    fn index(&self, file: &Arc<Source>) -> Option<usize> {
        self.recent.iter().rev().copied().find(|&i| {
            let f = &self.files[i];
            Arc::ptr_eq(f, file) || (f.path == file.path && f.text == file.text)
        })
    }

    fn remember(&mut self, file: &Arc<Source>, previous: Option<usize>) {
        let index = match previous {
            Some(i) => {
                self.recent.retain(|&old| old != i);
                i
            }
            None => {
                self.files.push(file.clone());
                self.files.len() - 1
            }
        };
        self.recent.push(index);
    }

    pub fn latest(&self, name: &ScriptPath) -> Option<&Source> {
        self.recent
            .iter()
            .rev()
            .map(|&i| self.files[i].as_ref())
            .find(|f| same_file(name, f))
    }

    pub fn list(&self) -> Vec<Value> {
        (0..self.files.len()).map(|i| self.describe(i)).collect()
    }

    pub fn text(&self, reference: usize) -> Option<&str> {
        self.files
            .get(reference.checked_sub(1)?)
            .map(|file| file.text.as_str())
    }

    pub fn source(&self, file: &Arc<Source>) -> Option<Value> {
        self.index(file).map(|i| self.describe(i))
    }

    fn describe(&self, index: usize) -> Value {
        let file = &self.files[index];
        if let Some(path) = &file.path {
            // A real path lets the editor bind the frame to its existing buffer.
            let path = path.as_path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            json!({"name":name, "path":path, "sourceReference":0})
        } else {
            json!({"name":file.name, "sourceReference":index+1})
        }
    }
}

pub(super) fn executable(file: &Source, line: usize, column: Option<usize>) -> bool {
    file.line(line).is_some_and(|s| {
        let text = s.trim_start();
        !text.is_empty()
            && !text.starts_with(':')
            && !crate::syntax::split_first_raw_word(text)
                .0
                .eq_ignore_ascii_case("rem")
            && column.is_none_or(|n| n <= s.encode_utf16().count())
    })
}

impl Adapter {
    pub(super) fn line_breakpoint(
        &self,
        id: Id,
        line: usize,
        column: Option<usize>,
        valid: bool,
    ) -> Value {
        let mut result = json!({"id":id,"line":line-self.line_offset,"verified":valid});
        if let Some(col) = column {
            result["column"] = json!(col - self.column_offset);
        }
        result
    }

    pub(super) fn source_loaded(&mut self, c: &Controller, file: &Arc<Source>) -> io::Result<()> {
        // CALL can reload the same script hundreds of times per second. A
        // pending breakpoint needs its first answer even when invalid. Later
        // loads matter to the editor only if that answer changes.
        let previous_index = self.sources.index(file);
        if previous_index.is_some_and(|i| self.sources.recent.last() == Some(&i)) {
            return Ok(());
        }

        let mut changes = Vec::new();
        for (&id, point) in &c.session.points.lock().unwrap().items {
            let Target::Line(name, line, column) = &point.target else {
                continue;
            };
            if !same_file(name, file) {
                continue;
            }
            let valid = executable(file, *line, *column);
            if self
                .sources
                .latest(name)
                .is_none_or(|previous| executable(previous, *line, *column) != valid)
            {
                changes.push(self.line_breakpoint(id, *line, *column, valid));
            }
        }
        self.sources.remember(file, previous_index);

        // The editor can block. Release the breakpoint lock before sending.
        for breakpoint in changes {
            self.send(event(
                "breakpoint",
                json!({"reason":"changed","breakpoint":breakpoint}),
            ))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reloading_a_command_keeps_existing_editor_references() {
        let mut sources = Sources::default();
        for text in ["echo one", "echo two", "echo one"] {
            let file = Source::new("<command>".into(), None, text.to_owned());
            sources.remember(&file, sources.index(&file));
        }
        let list = sources.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["sourceReference"], 1);
        assert_eq!(sources.text(1), Some("echo one"));
        assert_eq!(sources.text(2), Some("echo two"));
        let command = ScriptPath::new("<command>");
        assert_eq!(sources.latest(&command).unwrap().text, "echo one");
    }
}
