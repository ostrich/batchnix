//! Stream handles and descriptor tables.

use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::process::Stdio;
use std::sync::Arc;

#[derive(Clone)]
pub enum Stream {
    Inherit(usize),
    File(Arc<File>),
    Reader(Arc<PipeReader>),
    Writer(Arc<PipeWriter>),
    Null,
}

impl Stream {
    pub fn file(file: File) -> Self {
        Self::File(Arc::new(file))
    }

    pub fn copy_from_file(&mut self, mut input: File) -> io::Result<u64> {
        match self {
            Self::File(output) => io::copy(&mut input, &mut output.as_ref()),
            Self::Writer(output) => io::copy(&mut input, &mut output.as_ref()),
            _ => io::copy(&mut input, self),
        }
    }

    pub fn to_child_stdio(&self, fd: usize) -> io::Result<Stdio> {
        Ok(match self {
            Self::Inherit(original) if *original == fd => Stdio::inherit(),
            Self::Inherit(0) => clone_stdio(io::stdin())?,
            Self::Inherit(1) => clone_stdio(io::stdout())?,
            Self::Inherit(_) => clone_stdio(io::stderr())?,
            Self::File(file) => file.try_clone()?.into(),
            Self::Reader(reader) => reader.try_clone()?.into(),
            Self::Writer(writer) => writer.try_clone()?.into(),
            Self::Null => Stdio::null(),
        })
    }

    pub fn write_line_ending(&mut self) -> io::Result<()> {
        self.write_all(self.line_ending_bytes())
    }

    pub fn line_ending_bytes(&self) -> &'static [u8] {
        // Shell-generated pipe and file records use Windows line endings.
        let windows = cfg!(windows) || matches!(self, Self::File(_) | Self::Writer(_));
        if windows { b"\r\n" } else { b"\n" }
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        match self {
            Stream::Inherit(1) => {
                let mut stdout = io::stdout().lock();
                stdout.write_all(line.as_bytes())?;
                stdout.write_all(if cfg!(windows) { b"\r\n" } else { b"\n" })
            }
            Stream::Inherit(2) => {
                let mut stderr = io::stderr().lock();
                stderr.write_all(line.as_bytes())?;
                stderr.write_all(if cfg!(windows) { b"\r\n" } else { b"\n" })
            }
            Stream::File(_) | Stream::Writer(_) if line.len() <= 254 => {
                let mut buffer = [0; 256];
                buffer[..line.len()].copy_from_slice(line.as_bytes());
                buffer[line.len()..line.len() + 2].copy_from_slice(b"\r\n");
                self.write_all(&buffer[..line.len() + 2])
            }
            Stream::Null => Ok(()),
            _ => {
                self.write_all(line.as_bytes())?;
                self.write_line_ending()
            }
        }
    }

    pub fn is_terminal(&self) -> bool {
        use std::io::IsTerminal;
        match self {
            Self::Inherit(0) => io::stdin().is_terminal(),
            Self::Inherit(1) => io::stdout().is_terminal(),
            Self::Inherit(_) => io::stderr().is_terminal(),
            _ => false,
        }
    }
}

#[cfg(unix)]
fn clone_stdio(handle: impl std::os::fd::AsFd) -> io::Result<Stdio> {
    Ok(handle.as_fd().try_clone_to_owned()?.into())
}

#[cfg(windows)]
fn clone_stdio(handle: impl std::os::windows::io::AsHandle) -> io::Result<Stdio> {
    Ok(handle.as_handle().try_clone_to_owned()?.into())
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Inherit(0) => io::stdin().read(buffer),
            Self::File(file) => file.as_ref().read(buffer),
            Self::Reader(reader) => reader.as_ref().read(buffer),
            Self::Null => Ok(0),
            _ => Err(io::Error::other("Handle is not readable")),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Self::Inherit(1) => io::stdout().write(buffer),
            Self::Inherit(2) => io::stderr().write(buffer),
            Self::File(file) => file.as_ref().write(buffer),
            Self::Writer(writer) => writer.as_ref().write(buffer),
            Self::Null => Ok(buffer.len()),
            _ => Err(io::Error::other("Handle is not writable")),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Inherit(1) => io::stdout().flush(),
            Self::Inherit(2) => io::stderr().flush(),
            Self::File(file) => file.as_ref().flush(),
            Self::Writer(writer) => writer.as_ref().flush(),
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum OutputEncoding {
    #[default]
    Default,
    Oem437,
    Utf16Le,
}

#[derive(Clone)]
pub struct Streams {
    standard: [Stream; 3],
    additional: [Option<Stream>; 7],
    pub(crate) output_encoding: OutputEncoding,
}

impl Default for Streams {
    fn default() -> Self {
        Self::new([Stream::Inherit(0), Stream::Inherit(1), Stream::Inherit(2)])
    }
}

impl Streams {
    pub fn new(standard: [Stream; 3]) -> Self {
        Self {
            standard,
            additional: std::array::from_fn(|_| None),
            output_encoding: OutputEncoding::Default,
        }
    }

    pub fn stdin(&self) -> &Stream {
        &self.standard[0]
    }

    pub fn stdin_mut(&mut self) -> &mut Stream {
        &mut self.standard[0]
    }

    pub fn stdout(&self) -> &Stream {
        &self.standard[1]
    }

    pub fn stdout_mut(&mut self) -> &mut Stream {
        &mut self.standard[1]
    }

    pub fn stderr(&self) -> &Stream {
        &self.standard[2]
    }

    pub(crate) fn stderr_mut(&mut self) -> &mut Stream {
        &mut self.standard[2]
    }

    pub fn redirect(&mut self, fd: usize, stream: Stream) -> io::Result<()> {
        if let Some(target) = self.standard.get_mut(fd) {
            *target = stream;
        } else if let Some(target) = self.additional.get_mut(fd - self.standard.len()) {
            *target = Some(stream);
        } else {
            return Err(io::Error::other("Invalid redirection handle"));
        }
        Ok(())
    }

    pub fn stream_for_descriptor(&self, fd: usize) -> io::Result<&Stream> {
        self.standard
            .get(fd)
            .or_else(|| {
                self.additional
                    .get(fd - self.standard.len())
                    .and_then(Option::as_ref)
            })
            .ok_or_else(|| io::Error::other("Invalid redirection handle"))
    }

    pub fn write_stdout_line(&mut self, line: &str) -> io::Result<()> {
        self.write_text(1, line, true)
    }

    pub fn write_stderr_line(&mut self, line: &str) -> io::Result<()> {
        self.write_text(2, line, true)
    }

    pub(crate) fn write_stdout_text(&mut self, text: &str) -> io::Result<()> {
        self.write_text(1, text, false)
    }

    // CMD's text encoding switches apply to redirected shell output. A live
    // terminal retains its normal encoding.
    fn write_text(&mut self, descriptor: usize, text: &str, line: bool) -> io::Result<()> {
        let stream = &mut self.standard[descriptor];
        let encoding = if self.output_encoding == OutputEncoding::Default || stream.is_terminal() {
            OutputEncoding::Default
        } else {
            self.output_encoding
        };
        let ending = if line { "\r\n" } else { "" };
        match encoding {
            OutputEncoding::Default if line => stream.write_line(text),
            OutputEncoding::Default => stream.write_all(text.as_bytes()),
            OutputEncoding::Oem437 => {
                let bytes: Vec<_> = text
                    .chars()
                    .chain(ending.chars())
                    .map(super::oem437::encode_char)
                    .collect();
                stream.write_all(&bytes)
            }
            OutputEncoding::Utf16Le => {
                let bytes: Vec<_> = text
                    .encode_utf16()
                    .chain(ending.encode_utf16())
                    .flat_map(u16::to_le_bytes)
                    .collect();
                stream.write_all(&bytes)
            }
        }
    }

    // Read only through the next line. Another command may inherit the same
    // stdin binding and must be able to read the bytes that follow.
    pub fn read_line(&mut self) -> io::Result<Option<String>> {
        let mut bytes = Vec::new();
        let mut byte = [0];
        while self.standard[0].read(&mut byte)? != 0 {
            if byte[0] == b'\n' {
                return Ok(Some(
                    String::from_utf8_lossy(&bytes)
                        .trim_end_matches('\r')
                        .to_owned(),
                ));
            }
            bytes.push(byte[0]);
        }
        Ok((!bytes.is_empty()).then(|| String::from_utf8_lossy(&bytes).into_owned()))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Seek, SeekFrom};

    use super::*;

    #[test]
    fn standard_line_writes_follow_duplicated_descriptors() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        let mut streams = Streams::default();
        assert!(streams.stream_for_descriptor(3).is_err());
        assert!(streams.stream_for_descriptor(10).is_err());
        assert!(streams.redirect(10, Stream::Null).is_err());

        streams.redirect(3, Stream::file(file.try_clone()?))?;
        streams.redirect(1, streams.stream_for_descriptor(3)?.clone())?;
        streams.redirect(3, Stream::Null)?;
        streams.redirect(2, streams.stream_for_descriptor(1)?.clone())?;
        streams.write_stdout_line("output")?;
        streams.write_stderr_line("diagnostic")?;

        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"output\r\ndiagnostic\r\n");
        Ok(())
    }
}
