//! CHCP host delegation and portable code-page state.

#[cfg(windows)]
use std::path::Path;
use std::sync::atomic::Ordering;

use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::ArgumentTail;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: ArgumentTail<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    #[cfg(windows)]
    if let Some(root) = shell.env.get("SYSTEMROOT")
        && crate::platform::code_page::console_output_code_page().is_some()
    {
        let command = Path::new(root).join("System32").join("chcp.com");
        if command.is_file() {
            let result = shell.dispatch(
                crate::shell::ExpandedCommand::forwarded(format!(
                    "\"{}\" {}",
                    command.display(),
                    argument_tail.source()
                )),
                streams,
            );
            if let Some(page) = crate::platform::code_page::console_output_code_page() {
                shell
                    .console_code_page
                    .store(page as u16, Ordering::Relaxed);
            }
            return result;
        }
    }
    let args = argument_tail.decoded();
    if !args.is_empty() {
        // Unix terminals retain their native encoding. This state provides
        // query/set behavior for batch scripts that save and restore a page.
        const PAGES: &[u16] = &[
            437, 850, 852, 855, 857, 860, 861, 863, 865, 866, 869, 936, 65001,
        ];
        let page = match args.as_slice() {
            [number] => number
                .parse()
                .ok()
                .filter(|page| PAGES.contains(page) || crate::io::encoding::codec(*page).is_some()),
            _ => None,
        };
        let Some(page) = page else {
            streams.write_stderr_line("Invalid code page")?;
            return shell.complete_with_status(1);
        };
        shell.console_code_page.store(page, Ordering::Relaxed);
    }
    let page = shell.active_page();
    streams.write_stdout_line(&format!("Active code page: {page}"))?;
    shell.complete_with_status(0)
}
