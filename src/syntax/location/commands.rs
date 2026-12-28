//! Find command starts without evaluating expressions or running the script.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use super::{Source, SourceMap};
use crate::syntax::{Atom, read_mapped, split_chain};

pub(super) fn collect(file: &Arc<Source>) -> BTreeSet<(usize, usize)> {
    let mut starts = BTreeSet::new();
    if file.path.is_none() {
        // /C is already one logical statement and uses single FOR percents.
        scan(file, 1, &file.text, &[], &mut starts);
        return starts;
    }

    let mut lines = file.text.lines().enumerate();
    while let Some((index, line)) = lines.next() {
        if line.trim().is_empty() || line.trim_start().starts_with(':') {
            continue;
        }
        let mut joined = Cow::Borrowed(line);
        let mut offsets = Vec::new();
        read_mapped(
            &mut joined,
            || Ok(lines.next().map(|(_, line)| line)),
            |offset| offsets.push(offset),
        )
        .expect("reading lines from memory cannot fail");
        scan(file, index + 1, &joined, &offsets, &mut starts);
    }
    starts
}

fn scan(
    file: &Arc<Source>,
    line: usize,
    text: &str,
    offsets: &[usize],
    starts: &mut BTreeSet<(usize, usize)>,
) {
    let mut map = SourceMap::new(file.clone(), line, text, offsets);
    // The FOR parser expects %i even when the batch file says %%i. Keep
    // columns tied to the original text and leave live variables untouched.
    let folded;
    let text = if file.path.is_some() && text.contains("%%") {
        folded = text.replace("%%", "%");
        let replacements: Vec<_> = text
            .match_indices("%%")
            .enumerate()
            .map(|(i, (at, _))| (at, at + 2, at - i, at - i + 1))
            .collect();
        map.expanded(&folded, &replacements);
        folded.as_str()
    } else {
        text
    };

    // Each chain member and pipeline stage can run, regardless of which
    // branch this invocation takes. Walk nested bodies without recursion.
    let mut pending = vec![text];
    while let Some(body) = pending.pop() {
        for (part, _) in split_chain(body, true) {
            let atom = Atom::new(part);
            if let Some(loc) = atom.stop_source().and_then(|s| map.location(s)) {
                starts.insert((loc.line, loc.column));
            }
            children(&atom, &mut pending);
        }
    }
}

fn children<'a>(atom: &Atom<'a>, pending: &mut Vec<&'a str>) {
    match atom {
        Atom::Group(group) => pending.push(group.body.source()),
        Atom::For(_, command) => {
            if let Ok(operands) = &command.operands {
                pending.push(operands.body.source());
            }
        }
        Atom::If(_, command) => {
            let branch = command
                .unary
                .as_ref()
                .map(|(.., branch)| branch)
                .or_else(|| command.comparison.as_ref().map(|(.., branch)| branch));
            if let Some(branch) = branch {
                pending.push(branch.then.source());
                if let Some(otherwise) = &branch.otherwise {
                    pending.push(otherwise.source());
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filesystem::ScriptPath;

    #[test]
    fn command_starts_use_physical_lines_and_utf16_columns() {
        let text = concat!(
            "@echo 😀 & @echo after\r\n",
            "for %%g in (a b) do echo %%g & echo end\r\n",
            "if 1==1 (echo yes) else (echo no)\r\n",
            "echo continued ^\r\n",
            "  more & echo after\r\n",
            "(\r\n",
            "  echo yes | find \"yes\"\r\n",
            ")\r\n",
            ":label\r\n",
            "@rem comment\r\n",
        );
        let file = Source::new(
            "test.cmd".into(),
            Some(ScriptPath::new("test.cmd")),
            text.into(),
        );
        assert_eq!(
            collect(&file),
            BTreeSet::from([
                (1, 2),
                (1, 13),
                (2, 1),
                (2, 21),
                (2, 32),
                (3, 1),
                (3, 10),
                (3, 26),
                (4, 1),
                (5, 10),
                (7, 3),
                (7, 14),
            ])
        );
    }

    #[test]
    fn inline_for_uses_single_percents() {
        let file = Source::new(
            "<command>".into(),
            None,
            "for %i in (a b) do echo %i".into(),
        );
        assert_eq!(collect(&file), BTreeSet::from([(1, 1), (1, 20)]));
    }
}
