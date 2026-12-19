//! Expansion of PROMPT escape codes.

use super::Shell;
use crate::calendar;
use crate::filesystem::ShellPaths;

impl Shell {
    pub(crate) fn render_prompt(&self) -> String {
        let value = self.env.get("PROMPT").map(String::as_str).unwrap_or("$P$G");
        let mut chars = value.chars();
        let mut output = String::new();
        while let Some(ch) = chars.next() {
            if ch != '$' {
                output.push(ch);
                continue;
            }
            match chars.next().map(|ch| ch.to_ascii_uppercase()) {
                Some('P') => output.push_str(&self.paths.display_working_dir()),
                Some('N') => {
                    if let Some((drive, _)) =
                        ShellPaths::drive_prefix(&self.paths.display_working_dir())
                    {
                        output.push(drive);
                    }
                }
                Some('G') => output.push('>'),
                Some('L') => output.push('<'),
                Some('B') => output.push('|'),
                Some('Q') => output.push('='),
                Some('A') => output.push('&'),
                Some('C') => output.push('('),
                Some('F') => output.push(')'),
                Some('S') => output.push(' '),
                Some('D') => output.push_str(&calendar::cmd_date(calendar::now())),
                Some('T') => output.push_str(&calendar::cmd_time(calendar::now())),
                Some('V') => output.push_str(&format!("Batchnix {}", env!("CARGO_PKG_VERSION"))),
                Some('+') if self.extensions => {
                    output.extend(std::iter::repeat_n('+', self.directory_stack.len()));
                }
                Some('H') => output.push('\x08'),
                Some('E') => output.push('\x1b'),
                Some('_') => output.push('\n'),
                Some('$') => output.push('$'),
                _ => {}
            }
        }
        output
    }
}
