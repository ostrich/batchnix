//! COPY operand parsing and transfer planning.

mod concatenate;
mod parse;

use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use crate::filesystem::{self, WildcardMode};
use crate::io::Streams;
use crate::io::file::same_file_contents;
use crate::io::terminal::OverwritePolicy;
use crate::shell::{ExecutionResult, Shell};
use concatenate::{concatenate, concatenate_wildcards};

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let request = match Request::parse(shell, argument_tail) {
        Ok(request) => request,
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
            streams.write_stdout_line(&error.to_string())?;
            return shell.complete_with_status(1);
        }
        Err(error) => return Err(error),
    };
    let destination_operand = request
        .destination
        .as_ref()
        .map(|operand| operand.name.as_str());
    let destination_mode = request
        .destination
        .as_ref()
        .and_then(|operand| operand.mode);
    let wildcard_concatenation = request.concatenate_sources
        && !destination_operand.is_some_and(is_null)
        && request
            .sources
            .iter()
            .all(|operand| filesystem::has_wildcards(&operand.name));
    let resolved_destination = wildcard_concatenation
        .then(|| Destination::resolve(shell, destination_operand.unwrap_or(".")));
    if let Some(Ok(destination)) = &resolved_destination
        && !matches!(destination, Destination::File(_))
        && let Some(status) =
            concatenate_wildcards(shell, &request, destination, destination_mode, streams)?
    {
        return shell.complete_with_status(status);
    }
    let mut sources = Vec::new();
    let mut has_wildcard_source = false;
    let mut binary_after_wildcard = false;
    let mut first_missing = None;
    for (operand_index, operand) in request.sources.iter().enumerate() {
        let start = sources.len();
        let is_wildcard_source = filesystem::has_wildcards(&operand.name);
        let null_device = is_null(&operand.name);
        let mode = operand
            .mode
            .or(binary_after_wildcard.then_some(TransferMode::Binary));
        let (prefix, _) = filesystem::parent_pattern(&operand.name);
        sources.extend(
            filesystem::expand_operand(&shell.paths, &operand.name, WildcardMode::Dos)?
                .into_iter()
                .filter(|path| null_device || path.is_file())
                .enumerate()
                .map(|(match_index, path)| {
                    let display_path = if is_wildcard_source {
                        format!(
                            "{prefix}{}",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        )
                    } else {
                        operand.name.clone()
                    };
                    Source {
                        path,
                        display_path,
                        mode,
                        null_device,
                        starts_final_operand: operand_index + 1 == request.sources.len()
                            && match_index == 0,
                        wildcard_continuation: is_wildcard_source && match_index != 0,
                    }
                }),
        );
        if sources.is_empty() {
            if !shell.paths.resolve_path(prefix)?.is_dir() {
                streams.write_stdout_line("The system cannot find the path specified.")?;
                return shell.complete_with_status(1);
            }
            if is_wildcard_source {
                streams.write_stdout_line(&format!("{} ", operand.name))?;
                write_copy_count(streams, 0)?;
                streams.write_stderr_line("The system cannot find the file specified.")?;
            } else {
                streams.write_stdout_line("The system cannot find the file specified.")?;
            }
            return shell.complete_with_status(1);
        }
        if sources.len() == start && first_missing.is_none() {
            first_missing = Some((start, operand.name.as_str()));
        }
        // Once a wildcard contributes multiple inputs, stock COPY defaults
        // subsequent operands to binary. Explicit /A or /B still takes priority.
        binary_after_wildcard |= is_wildcard_source && sources.len() - start > 1;
        has_wildcard_source |= is_wildcard_source;
    }

    if destination_operand.is_some_and(is_null) {
        let joined = request.concatenate_sources || has_wildcard_source;
        for (index, source) in sources.iter().enumerate() {
            if joined && (index == 0 || !source.null_device) {
                streams.write_stdout_line(&source.display_path)?;
            }
            source.transfer_to(
                &mut io::sink(),
                source.mode.unwrap_or(if joined {
                    TransferMode::Ascii
                } else {
                    TransferMode::Binary
                }),
            )?;
        }
        write_copy_count(streams, 1)?;
        return shell.complete_with_status(0);
    }
    let destination = resolved_destination
        .unwrap_or_else(|| Destination::resolve(shell, destination_operand.unwrap_or(".")))?;
    if request.concatenate_sources
        || (has_wildcard_source && matches!(destination, Destination::File(_)))
    {
        let destination_mode =
            destination_mode.or_else(|| request.sources.last().and_then(|operand| operand.mode));
        concatenate(
            shell,
            &sources,
            (&destination, destination_operand.unwrap_or("")),
            destination_mode,
            &request.options,
            first_missing,
            streams,
        )
    } else {
        copy_files(
            shell,
            &sources,
            (&destination, destination_operand.unwrap_or(".")),
            destination_mode,
            &request.options,
            has_wildcard_source,
            streams,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransferMode {
    Ascii,
    Binary,
}

struct Operand {
    name: String,
    mode: Option<TransferMode>,
}

#[derive(Default)]
struct Options {
    overwrite: bool,
    verify: bool,
    preserve_link: bool,
    restartable: bool,
    decrypt: bool,
    use_short_names: bool,
}

struct Request {
    sources: Vec<Operand>,
    destination: Option<Operand>,
    concatenate_sources: bool,
    options: Options,
}

struct Source {
    path: PathBuf,
    display_path: String,
    mode: Option<TransferMode>,
    null_device: bool,
    starts_final_operand: bool,
    wildcard_continuation: bool,
}

impl Source {
    /// COPY can append to its own input by replacing the original name.
    /// Reject a second name for the same file. Renaming the temporary file
    /// over it would break a hard link or replace a symbolic link.
    fn is_target(&self, target: &Path) -> io::Result<bool> {
        use crate::platform::metadata::{is_link, same_entry, same_file};
        if self.null_device || !same_file(&self.path, target)? {
            return Ok(false);
        }
        if !same_entry(&self.path, target)? || is_link(&target.symlink_metadata()?) {
            return Err(io::Error::other("The file cannot be copied onto itself."));
        }
        Ok(true)
    }

    fn transfer_to(&self, output: &mut impl Write, mode: TransferMode) -> io::Result<()> {
        if let Some(mut input) = self.open()? {
            transfer(&mut input, output, mode)?;
        }
        Ok(())
    }

    fn open(&self) -> io::Result<Option<File>> {
        if self.null_device {
            Ok(None)
        } else {
            File::open(&self.path).map(Some)
        }
    }
}

fn is_null(name: &str) -> bool {
    name.eq_ignore_ascii_case("nul")
}

enum Destination {
    File(PathBuf),
    Directory(PathBuf),
    Wildcard { directory: PathBuf, mask: String },
}

impl Destination {
    fn resolve(shell: &Shell, name: &str) -> io::Result<Self> {
        let (parent, mask) = filesystem::parent_pattern(name);
        if filesystem::has_wildcards(mask) {
            return Ok(Self::Wildcard {
                directory: shell.paths.resolve_path(parent)?,
                mask: mask.to_owned(),
            });
        }
        let path = shell.paths.resolve_path(name)?;
        Ok(if path.is_dir() {
            Self::Directory(path)
        } else {
            Self::File(path)
        })
    }

    fn for_source(&self, source: &Path, use_short_names: bool) -> PathBuf {
        match self {
            Self::File(path) => path.clone(),
            Self::Directory(path)
            | Self::Wildcard {
                directory: path, ..
            } => {
                let original = source.file_name().unwrap_or_default();
                let short_name = if use_short_names {
                    filesystem::short_name(source, &original.to_string_lossy())
                } else {
                    String::new()
                };
                let name = if short_name.is_empty() {
                    original
                } else {
                    short_name.as_ref()
                };
                match self {
                    Self::Wildcard { mask, .. } => {
                        path.join(filesystem::rename_wildcard(&name.to_string_lossy(), mask))
                    }
                    _ => path.join(name),
                }
            }
        }
    }

    fn display(&self, name: &str, destination_path: &Path) -> String {
        let leaf = destination_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        match self {
            Self::File(_) => name.into(),
            Self::Wildcard { .. } => format!("{}{leaf}", filesystem::parent_pattern(name).0),
            Self::Directory(_) if name.is_empty() => leaf.into_owned(),
            Self::Directory(_) if name.ends_with(['/', '\\', ':']) => format!("{name}{leaf}"),
            Self::Directory(_) => {
                let separator = if name.contains('/') && !name.contains('\\') {
                    '/'
                } else {
                    '\\'
                };
                format!("{name}{separator}{leaf}")
            }
        }
    }
}

fn copy_files(
    shell: &mut Shell,
    sources: &[Source],
    destination: (&Destination, &str),
    destination_mode: Option<TransferMode>,
    options: &Options,
    list_sources: bool,
    streams: &mut Streams,
) -> ExecutionResult {
    let (destination, destination_operand) = destination;
    let mut overwrite = OverwritePolicy::new(options.overwrite);
    let mut count = 0;
    for source in sources {
        let destination_path = destination.for_source(&source.path, options.use_short_names);
        if list_sources {
            streams.write_stdout_line(&source.display_path)?;
        }
        if destination_path.exists() {
            if source.is_target(&destination_path)? {
                streams.write_stdout_line("The file cannot be copied onto itself.")?;
                write_copy_count(streams, count)?;
                return shell.complete_with_status(1);
            }
            if !overwrite.allows(streams, || {
                let shown = destination.display(destination_operand, &destination_path);
                format!("Overwrite {shown}? (Yes/No/All): ")
            })? {
                continue;
            }
        }
        // Restartable binary copies redraw the percentage on one line.
        // Text transfers use the ordinary stream path even with /Z.
        let progress =
            options.restartable && !source.null_device && source.mode != Some(TransferMode::Ascii);
        if progress {
            streams.write_stdout_text("\r  0% copied ")?;
        }
        if let Err(error) = copy_file(source, &destination_path, destination_mode, options) {
            if destination_path.ancestors().skip(1).any(Path::is_file) {
                streams.write_stderr_line("The system cannot find the path specified.")?;
                write_copy_count(streams, count)?;
                return shell.complete_with_status(1);
            }
            return Err(error);
        }
        if progress {
            streams.write_stdout_text("\r100% copied ")?;
        }
        count += 1;
    }
    write_copy_count(streams, count)?;
    shell.complete_with_status(0)
}

// A Samba client can set R without removing Unix write permission.
// Check it before either truncating a destination or replacing it by rename.
#[cfg(unix)]
fn check_writable(path: &Path, info: &std::fs::Metadata) -> io::Result<()> {
    if info.is_file() && crate::platform::metadata::readonly(path, info) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn copy_file(
    source: &Source,
    destination: &Path,
    mode: Option<TransferMode>,
    options: &Options,
) -> io::Result<()> {
    #[cfg(unix)]
    if let Ok(info) = destination.metadata() {
        check_writable(destination, &info)?;
    }
    if !source.null_device && options.preserve_link && source.path.symlink_metadata()?.is_symlink()
    {
        crate::platform::transfer::copy_link(&source.path, destination)?;
    } else if source.null_device || source.mode == Some(TransferMode::Ascii) {
        let input = source.open()?;
        let mut output = File::create(destination)?;
        if let Some(mut input) = input {
            transfer(&mut input, &mut output, TransferMode::Ascii)?;
        }
        if mode.or(source.mode) == Some(TransferMode::Ascii) {
            output.write_all(&[0x1a])?;
        }
    } else {
        copy_binary(&source.path, destination, options)?;
    }
    #[cfg(unix)]
    if !source.null_device {
        crate::platform::metadata::copied_file(&source.path, destination)?;
    } else {
        crate::platform::metadata::mark_written(destination);
    }
    decrypt(destination, options)
}

fn copy_binary(source: &Path, destination_path: &Path, options: &Options) -> io::Result<()> {
    crate::platform::transfer::copy_binary(source, destination_path, options.restartable)?;
    if options.verify && !same_file_contents(source, destination_path)? {
        return Err(io::Error::other("File verification failed"));
    }
    Ok(())
}

fn decrypt(_target: &Path, _options: &Options) -> io::Result<()> {
    #[cfg(windows)]
    if _options.decrypt {
        crate::platform::transfer::decrypt(_target)?;
    }
    Ok(())
}

fn transfer(input: &mut File, output: &mut impl Write, mode: TransferMode) -> io::Result<()> {
    if mode == TransferMode::Binary {
        io::copy(input, output)?;
        return Ok(());
    }
    let mut reader = BufReader::new(input);
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() {
            return Ok(());
        }
        if let Some(end) = memchr::memchr(0x1a, bytes) {
            return output.write_all(&bytes[..end]);
        }
        output.write_all(bytes)?;
        let count = bytes.len();
        reader.consume(count);
    }
}

fn write_copy_count(streams: &mut Streams, count: usize) -> io::Result<()> {
    streams.write_stdout_line(&format!("{count:>9} file(s) copied."))
}
