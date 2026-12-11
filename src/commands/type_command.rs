//! TYPE file selection and direct byte output.

use std::fs;
use std::io::{self, BufRead, BufReader, Write};

use super::options::operands;
use crate::filesystem::{self, WildcardMode};
use crate::io::{OutputEncoding, Streams, encoding};
use crate::shell::{ExecutionResult, Shell};

pub(super) fn run(
    shell: &mut Shell,
    arguments: Vec<String>,
    streams: &mut Streams,
) -> ExecutionResult {
    let operands = operands(arguments)?;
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
                write_unicode(file, streams.stdout_mut(), shell.active_page())?;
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

fn write_unicode(input: fs::File, output: &mut impl Write, page: u16) -> io::Result<()> {
    let mut input = BufReader::new(input);
    if input.fill_buf()?.starts_with(&[0xff, 0xfe]) {
        input.consume(2);
        io::copy(&mut input, output)?;
        return Ok(());
    }
    // A multibyte character can span two reads. Keep the decoder alive
    // until EOF (or the DOS end-of-text byte) so we don't split it.
    let mut decoder = encoding::codec(page).map(|enc| enc.new_decoder_without_bom_handling());
    let mut text = String::new();
    loop {
        let bytes = input.fill_buf()?;
        let count = bytes.iter().position(|&b| b == 0x1a).unwrap_or(bytes.len());
        let last = bytes.is_empty() || count < bytes.len();
        text.clear();
        if let Some(decoder) = &mut decoder {
            text.reserve(decoder.max_utf8_buffer_length(count).unwrap());
            let (_, read, _) = decoder.decode_to_string(&bytes[..count], &mut text, last);
            debug_assert_eq!(read, count);
        } else {
            text.push_str(&encoding::decode(page, &bytes[..count]));
        }
        let converted: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        output.write_all(&converted)?;
        if last {
            return Ok(());
        }
        input.consume(count);
    }
}
