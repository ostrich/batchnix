//! DOSKEY definitions retain their original command text.

use crate::{
    io::Streams,
    shell::{ExecutionResult, Shell},
};

use crate::io::encoding;

pub(super) fn run(shell: &mut Shell, tail: &str, streams: &mut Streams) -> ExecutionResult {
    let mut text = tail.trim_start();
    if text.is_empty() {
        return shell.complete_with_status(0);
    }
    while text.starts_with('/') {
        let Some(word) = crate::syntax::raw_argument_words(text).next() else {
            break;
        };
        text = text[word.source().len()..].trim_start();
        let arg = word.decode();
        match arg.to_ascii_uppercase().as_str() {
            "/H" | "/HISTORY" => {
                for line in &shell.doskey.history {
                    streams.write_stdout_line(line)?;
                }
            }
            "/M" | "/MACROS" | "/MACROS:ALL" | "/MACROS:CMD.EXE" => {
                if arg.to_ascii_uppercase().ends_with(":ALL") {
                    streams.write_stdout_line("[cmd.exe]")?;
                }
                for (name, value) in shell.doskey.macros.values() {
                    streams.write_stdout_line(&format!("{name}={value}"))?;
                }
            }
            "/REINSTALL" => shell.doskey.clear(),
            "/EXENAME=CMD.EXE" => (),
            option if option.starts_with("/LISTSIZE=") => {
                if let Ok(size) = option[10..].parse::<usize>() {
                    shell.doskey.resize(size);
                } else {
                    return shell.complete_with_status(1);
                }
            }
            option if option.starts_with("/MACROFILE=") => {
                let path = shell.paths.resolve_path(&arg[11..])?;
                let bytes = std::fs::read(path)?;
                for line in encoding::decode(shell.active_page(), &bytes)
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                {
                    if !shell.doskey.define(line) {
                        return shell.complete_with_status(1);
                    }
                }
            }
            _ => {
                streams.write_stderr_line(&format!("Invalid switch - {arg}"))?;
                return shell.complete_with_status(1);
            }
        }
    }
    let failed = !text.is_empty() && !shell.doskey.define(text);
    shell.complete_with_status(i32::from(failed))
}
