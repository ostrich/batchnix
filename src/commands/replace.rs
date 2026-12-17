//! REPLACE uses one source list for every destination directory.

use std::{fs, io, path::Path};

use super::compact::{self, Argument};
use crate::syntax::ArgumentTail;
use crate::{
    filesystem::{self, WildcardMode},
    io::{Streams, terminal},
    platform::{metadata, transfer::StagedFile},
    shell::{ExecutionResult, Shell},
};

pub(super) fn run(
    shell: &mut Shell,
    arguments: ArgumentTail<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    let mut options = Options::default();
    let mut operands = Vec::new();
    for part in compact::scan(arguments) {
        let word = part.decode();
        if let Argument::Operand(_) = part {
            operands.push(word);
            continue;
        }
        match word.to_ascii_uppercase().as_str() {
            "/A" => options.add = true,
            "/P" => options.prompt = true,
            "/R" => options.readonly = true,
            "/S" => options.recursive = true,
            "/W" => options.wait = true,
            "/U" => options.update = true,
            _ => {
                streams.write_stderr_line(&format!("Invalid switch - {word}"))?;
                return shell.complete_with_status(11);
            }
        }
    }
    let (status, message) = if options.add && (options.recursive || options.update) {
        (11, "Invalid parameter combination".to_owned())
    } else if !(1..=2).contains(&operands.len()) {
        (11, "Invalid number of parameters".to_owned())
    } else {
        let destination = shell
            .paths
            .resolve_path(operands.get(1).map_or(".", String::as_str))?;
        if !destination.is_dir() {
            (
                3,
                format!(
                    "Path not found - {}",
                    shell.paths.display_path(&destination)
                ),
            )
        } else {
            match options.execute(shell, streams, &operands[0], &destination) {
                Ok(()) => return shell.complete_with_status(0),
                Err(error) => (5, error.to_string()),
            }
        }
    };
    streams.write_stderr_line(&message)?;
    streams.write_stdout_line(if options.add {
        "No files added"
    } else {
        "No files replaced"
    })?;
    shell.complete_with_status(status)
}

#[derive(Default)]
struct Options {
    add: bool,
    prompt: bool,
    readonly: bool,
    recursive: bool,
    wait: bool,
    update: bool,
}

impl Options {
    fn execute(
        &self,
        shell: &Shell,
        streams: &mut Streams,
        operand: &str,
        destination: &Path,
    ) -> io::Result<()> {
        if self.wait {
            streams.write_stdout_line("Press any key to continue . . .")?;
            terminal::key(streams, None)?;
        }
        let sources = filesystem::expand_operand(&shell.paths, operand, WildcardMode::Dos)?;
        let mut visit = |dir: &Path, _: &filesystem::Directory| {
            for source in sources.iter().filter(|path| path.is_file()) {
                let target = shell.paths.resolve_case_insensitive(
                    &dir.join(source.file_name().unwrap()).to_string_lossy(),
                )?;
                let previous = metadata::existing_entry(&target)?;
                if self.add == previous.is_some() {
                    continue;
                }
                let info = source.metadata()?;
                if let Some(old) = previous {
                    if metadata::is_link(&old)
                        || !old.is_file()
                        || metadata::same_file(source, &target)?
                    {
                        continue;
                    }
                    if self.update && info.modified()? <= old.modified()? {
                        continue;
                    }
                    if !self.readonly
                        && metadata::dos_attributes(&target, &old) & metadata::READONLY != 0
                    {
                        return Err(io::Error::other(format!(
                            "Access denied - {}",
                            target.display()
                        )));
                    }
                }
                let name = shell.paths.display_path(&target);
                if self.prompt
                    && !terminal::confirm(
                        streams,
                        &format!(
                            "{} {name}? (Y/N) ",
                            if self.add { "Add" } else { "Replace" }
                        ),
                    )?
                {
                    continue;
                }
                let staged = StagedFile::new(&target)?;
                fs::copy(source, staged.path())?;
                staged.as_file().set_modified(info.modified()?)?;
                #[cfg(unix)]
                metadata::copied_file(source, staged.path())?;
                staged.install_with_attributes()?;
                streams.write_stdout_line(&format!(
                    "{} {name}",
                    if self.add { "Adding" } else { "Replacing" }
                ))?;
            }
            Ok(())
        };
        if self.recursive {
            filesystem::walk(destination, &mut visit)
        } else {
            visit(destination, &filesystem::Directory::new(destination))
        }
    }
}
