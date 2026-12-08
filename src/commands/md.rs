//! MD and MKDIR directory creation under the current extension mode.

use std::{fs, io};

use super::options::operands;
use crate::io::Streams;
use crate::shell::{ExecutionResult, Shell};

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    _streams: &mut Streams,
) -> ExecutionResult {
    for arg in operands(argument_tail)? {
        let path = shell.paths.resolve_path(&arg)?;
        if path.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("A subdirectory or file {arg} already exists."),
            ));
        }
        if shell.extensions {
            fs::create_dir_all(path)?;
        } else {
            fs::create_dir(path)?;
        }
    }
    shell.succeed_preserving_errorlevel()
}
