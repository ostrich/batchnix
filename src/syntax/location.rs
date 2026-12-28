//! Relate slices of a prepared statement to the decoded script on disk.

mod commands;

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use crate::filesystem::ScriptPath;

#[derive(Debug)]
pub(crate) struct Source {
    pub name: String,
    pub path: Option<ScriptPath>,
    pub text: String,
    starts: Vec<usize>,
    commands: OnceLock<BTreeSet<(usize, usize)>>,
}

impl Source {
    pub fn new(name: String, path: Option<ScriptPath>, text: String) -> Arc<Self> {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        Arc::new(Self {
            name,
            path,
            text,
            starts,
            commands: OnceLock::new(),
        })
    }

    /// Build the index only for sources where an editor asks to bind a breakpoint.
    pub fn can_break(self: &Arc<Self>, line: usize, column: Option<usize>) -> bool {
        let starts = self.commands.get_or_init(|| commands::collect(self));
        match column {
            Some(col) => starts.contains(&(line, col)),
            None => starts
                .range((line, 1)..=(line, usize::MAX))
                .next()
                .is_some(),
        }
    }

    pub fn line(&self, number: usize) -> Option<&str> {
        let start = *self.starts.get(number.checked_sub(1)?)?;
        let end = self.starts.get(number).copied().unwrap_or(self.text.len());
        Some(self.text[start..end].trim_end_matches(['\r', '\n']))
    }

    pub fn label_target(&self, label: &str, line: usize) -> bool {
        for index in (1..line).rev() {
            let Some(text) = self.line(index) else {
                return false;
            };
            let text = super::args::command_text(text);
            if text.is_empty()
                || text.starts_with("::")
                || super::split_first_raw_word(text)
                    .0
                    .eq_ignore_ascii_case("rem")
            {
                continue;
            }
            if let Some(name) = text.strip_prefix(':') {
                if super::split_first_raw_word(name)
                    .0
                    .eq_ignore_ascii_case(label)
                {
                    return true;
                }
            } else {
                break;
            }
        }
        false
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Location {
    pub file: Arc<Source>,
    pub line: usize,
    // One-based UTF-16 columns match DAP, even for non-BMP characters.
    pub column: usize,
}

impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.file.name, self.line, self.column)
    }
}

/// Only allocated while debugging. Each byte points at its original byte in
/// the file. Replacement text points at the expression that generated it.
#[derive(Clone)]
pub(crate) struct SourceMap {
    file: Arc<Source>,
    offsets: Vec<usize>,
    base: usize,
}

impl SourceMap {
    pub fn new(file: Arc<Source>, line: usize, joined: &str, continuations: &[usize]) -> Self {
        let mut offsets = Vec::with_capacity(joined.len());
        for (i, start) in std::iter::once(0)
            .chain(continuations.iter().copied())
            .enumerate()
        {
            let end = continuations.get(i).copied().unwrap_or(joined.len());
            let at = file.starts[line + i - 1];
            offsets.extend(at..at + (end - start));
        }
        Self {
            file,
            offsets,
            base: joined.as_ptr().addr(),
        }
    }

    // The executor only asks about live slices of the current statement.
    // Never dereference a saved address. Reparsed commands with a different
    // backing allocation inherit the calling operation's location.
    fn offset(&self, part: &str) -> Option<usize> {
        let start = part.as_ptr().addr().checked_sub(self.base)?;
        (start + part.len() <= self.offsets.len()).then_some(start)
    }

    pub fn location(&self, part: &str) -> Option<Location> {
        let offset = *self.offsets.get(self.offset(part)?)?;
        let line = self.file.starts.partition_point(|&start| start <= offset);
        let column = self.file.text[self.file.starts[line - 1]..offset]
            .encode_utf16()
            .count()
            + 1;
        Some(Location {
            file: self.file.clone(),
            line,
            column,
        })
    }

    pub fn expanded(&mut self, text: &str, replacements: &[(usize, usize, usize, usize)]) {
        if !replacements.is_empty() {
            let mut output = Vec::with_capacity(text.len());
            let mut copied = 0;
            for &(start, end, out, next) in replacements {
                output.extend_from_slice(&self.offsets[copied..start]);
                debug_assert_eq!(output.len(), out);
                output.resize(next, self.offsets[start]);
                copied = end;
            }
            output.extend_from_slice(&self.offsets[copied..]);
            self.offsets = output;
        }
        self.base = text.as_ptr().addr();
    }

    pub fn restarted(
        &self,
        source: &str,
        restarted: &str,
        parts: &[(usize, &str)],
    ) -> Option<Self> {
        let mut offsets = vec![self.offsets[self.offset(source)?]; restarted.len()];
        for &(to, part) in parts {
            let from = self.offset(part)?;
            offsets[to..to + part.len()].copy_from_slice(&self.offsets[from..from + part.len()]);
        }
        Some(Self {
            file: self.file.clone(),
            offsets,
            base: restarted.as_ptr().addr(),
        })
    }
}
