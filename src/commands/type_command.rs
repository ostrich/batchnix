//! TYPE file selection and direct byte output.

use std::fs;
use std::io::{self, BufRead, BufReader, Write};

use super::options::operands;
use crate::filesystem::{self, WildcardMode};
use crate::io::{OutputEncoding, Streams, oem437};
use crate::shell::{ExecutionResult, Shell};

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let operands = operands(argument_tail)?;
    let mut inputs = Vec::with_capacity(operands.len());
    let mut multiple = operands.len() > 1;
    for operand in operands {
        let wildcard = filesystem::has_wildcards(&operand);
        let mut paths = filesystem::expand_operand(&shell.paths, &operand, WildcardMode::Dos)?;
        if wildcard {
            paths.retain(|path| !path.is_dir());
        }
        // A wildcard prints a filename heading even when only one file matches.
        multiple |= wildcard && !paths.is_empty();
        inputs.push((operand, paths));
    }
    let mut failed = false;
    for (operand, paths) in inputs {
        if paths.is_empty() {
            failed = true;
            streams.write_stderr_line("The system cannot find the file specified.")?;
            if multiple {
                streams
                    .write_stderr_line(&format!("Error occurred while processing: {operand}."))?;
            }
        }
        for path in paths {
            let file = fs::File::open(&path)?;
            if multiple {
                let label = filesystem::matched_operand_name(&operand, &path);
                streams.write_stderr_line("")?;
                streams.write_stderr_line(&label)?;
                streams.write_stderr_line("")?;
            }
            if streams.output_encoding == OutputEncoding::Utf16Le && !streams.stdout().is_terminal()
            {
                write_unicode(file, streams.stdout_mut())?;
            } else {
                streams.stdout_mut().copy_from_file(file)?;
            }
            if multiple {
                streams.write_stderr_line("")?;
            }
        }
    }
    if failed {
        shell.complete_with_status(1)
    } else {
        shell.succeed_preserving_errorlevel()
    }
}

fn write_unicode(input: fs::File, output: &mut impl Write) -> io::Result<()> {
    let mut input = BufReader::new(input);
    if input.fill_buf()?.starts_with(&[0xff, 0xfe]) {
        input.consume(2);
        io::copy(&mut input, output)?;
        return Ok(());
    }
    let mut converted = Vec::new();
    loop {
        let bytes = input.fill_buf()?;
        if bytes.is_empty() {
            return Ok(());
        }
        let end = bytes.iter().position(|&byte| byte == 0x1a);
        let count = end.unwrap_or(bytes.len());
        converted.clear();
        converted.extend(
            bytes[..count]
                .iter()
                .flat_map(|&byte| (oem437::decode_byte(byte) as u16).to_le_bytes()),
        );
        output.write_all(&converted)?;
        if end.is_some() {
            return Ok(());
        }
        input.consume(count);
    }
}
