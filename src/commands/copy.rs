//! COPY operand parsing and transfer planning.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use super::options::is_switch;
use crate::filesystem::{self, WildcardMode};
use crate::io::Streams;
use crate::io::file::same_file_contents;
use crate::io::terminal::OverwritePolicy;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::QuoteState;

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

#[derive(PartialEq, Eq)]
enum OperandPosition {
    Source,
    JoinOrDestination,
    Done,
}

impl Request {
    fn parse(shell: &Shell, argument_tail: &str) -> io::Result<Self> {
        let mut request = Self {
            sources: Vec::new(),
            destination: None,
            concatenate_sources: false,
            options: Options {
                overwrite: shell.in_batch(),
                ..Options::default()
            },
        };
        let defaults = shell.env.get("COPYCMD").map_or("", String::as_str);
        let mut mode = None;
        let mut position = OperandPosition::Source;
        for token in tokenize_operands(shell, defaults)
            .into_iter()
            .chain(tokenize_operands(shell, argument_tail))
        {
            let Token::Word(arg) = token else {
                if position != OperandPosition::JoinOrDestination {
                    return Err(invalid_syntax());
                }
                request.concatenate_sources = true;
                position = OperandPosition::Source;
                continue;
            };
            match arg.to_ascii_uppercase().as_str() {
                "/A" | "/B" => {
                    let selected = if arg.eq_ignore_ascii_case("/A") {
                        TransferMode::Ascii
                    } else {
                        TransferMode::Binary
                    };
                    if let Some(destination_operand) = &mut request.destination {
                        destination_operand.mode = Some(selected);
                    } else {
                        mode = Some(selected);
                        if let Some(source) = request.sources.last_mut() {
                            source.mode = mode;
                        }
                    }
                }
                "/Y" => request.options.overwrite = true,
                "/-Y" => request.options.overwrite = false,
                "/V" => request.options.verify = true,
                "/L" => request.options.preserve_link = true,
                "/D" if cfg!(windows) => request.options.decrypt = true,
                "/N" if cfg!(windows) => request.options.use_short_names = true,
                "/D" | "/N" => {
                    return Err(io::Error::other(format!(
                        "COPY {arg} is unavailable on this host"
                    )));
                }
                "/Z" => {
                    request.options.restartable = true;
                    if !cfg!(windows) && argument_tail.contains("\\\\") {
                        return Err(io::Error::other(
                            "Restartable COPY of network files is unavailable",
                        ));
                    }
                }
                _ if is_switch(&arg) => {
                    return Err(io::Error::other(format!("Unsupported COPY option: {arg}")));
                }
                _ if arg.is_empty() => return Err(invalid_syntax()),
                _ => match position {
                    OperandPosition::Source => {
                        request.sources.push(Operand { name: arg, mode });
                        position = OperandPosition::JoinOrDestination;
                    }
                    OperandPosition::JoinOrDestination => {
                        request.destination = Some(Operand {
                            name: arg,
                            mode: None,
                        });
                        position = OperandPosition::Done;
                    }
                    OperandPosition::Done => return Err(invalid_syntax()),
                },
            }
        }
        if request.sources.is_empty() {
            return Err(invalid_syntax());
        }
        Ok(request)
    }
}

enum Token {
    Word(String),
    Join,
}

fn tokenize_operands(shell: &Shell, argument_tail: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut switches = Vec::new();
    let mut quotes = QuoteState::default();
    let mut present = false;
    let mut chars = argument_tail.chars();
    while let Some(ch) = chars.next() {
        let escaped = quotes.is_unquoted() && ch == '^';
        let ch = if escaped {
            chars.next().unwrap_or('^')
        } else {
            ch
        };
        match ch {
            '"' if !escaped => {
                quotes.toggle();
                present = true;
            }
            '+' if quotes.is_unquoted() => {
                finish_word(shell, &mut tokens, &mut word, &mut switches, &mut present);
                tokens.push(Token::Join);
            }
            c if quotes.is_unquoted() && !escaped && c.is_whitespace() => {
                finish_word(shell, &mut tokens, &mut word, &mut switches, &mut present);
            }
            ch => {
                if ch == '/' && quotes.is_unquoted() && !escaped {
                    // Keep offsets of unquoted slashes until finish_word can interpret COPY's
                    // attached switches separately from any pathname text.
                    switches.push(word.len());
                }
                word.push(ch);
                present = true;
            }
        }
    }
    finish_word(shell, &mut tokens, &mut word, &mut switches, &mut present);
    tokens
}

fn finish_word(
    shell: &Shell,
    tokens: &mut Vec<Token>,
    word: &mut String,
    switches: &mut Vec<usize>,
    present: &mut bool,
) {
    if !std::mem::take(present) {
        return;
    }
    let text = std::mem::take(word);
    let switch_name = |value: &str| {
        ["A", "B", "D", "L", "N", "V", "Y", "-Y", "Z"]
            .iter()
            .any(|name| name.eq_ignore_ascii_case(value))
    };
    let mut split = None;
    for (index, &start) in switches.iter().enumerate().rev() {
        let end = switches.get(index + 1).copied().unwrap_or(text.len());
        if !switch_name(&text[start + 1..end]) {
            break;
        }
        split = Some(index);
    }
    if let Some(index) = split {
        let start = switches[index];
        let prefix = &text[..start];
        // On Unix an existing directory prefix can introduce a real path
        // component named, for example, "a". Keep native path operands usable.
        let native_path = cfg!(unix)
            && start != 0
            && (text.starts_with('/')
                || shell
                    .paths
                    .resolve_path(prefix)
                    .is_ok_and(|path| path.is_dir()));
        if !native_path {
            if start != 0 {
                tokens.push(Token::Word(prefix.to_owned()));
            }
            for (index, &start) in switches.iter().enumerate().skip(index) {
                let end = switches.get(index + 1).copied().unwrap_or(text.len());
                tokens.push(Token::Word(text[start..end].to_owned()));
            }
            switches.clear();
            return;
        }
    }
    tokens.push(Token::Word(text));
    switches.clear();
}

fn invalid_syntax() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "The syntax of the command is incorrect.",
    )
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
            if !source.null_device
                && crate::platform::metadata::same_file(&source.path, &destination_path)?
            {
                if source.path.canonicalize()? == destination_path.canonicalize()? {
                    streams.write_stdout_line("The file cannot be copied onto itself.")?;
                    write_copy_count(streams, count)?;
                    return shell.complete_with_status(1);
                }
                return Err(io::Error::other("The file cannot be copied onto itself."));
            }
            if !overwrite.allows(streams, || {
                let shown = destination.display(destination_operand, &destination_path);
                format!("Overwrite {shown}? (Yes/No/All): ")
            })? {
                continue;
            }
        }
        if let Err(error) = copy_file(source, &destination_path, destination_mode, options) {
            if destination_path.ancestors().skip(1).any(Path::is_file) {
                streams.write_stderr_line("The system cannot find the path specified.")?;
                write_copy_count(streams, count)?;
                return shell.complete_with_status(1);
            }
            return Err(error);
        }
        count += 1;
    }
    write_copy_count(streams, count)?;
    shell.complete_with_status(0)
}

fn copy_file(
    source: &Source,
    destination: &Path,
    mode: Option<TransferMode>,
    options: &Options,
) -> io::Result<()> {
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

fn is_concat_target(source: &Source, target: &Path, target_exists: bool) -> io::Result<bool> {
    if source.null_device
        || !target_exists
        || !crate::platform::metadata::same_file(&source.path, target)?
    {
        return Ok(false);
    }
    // Staging permits same-name concatenation. Refuse an alias that would
    // otherwise hide a destructive overwrite of another name.
    if source.path.canonicalize()? != target.canonicalize()? {
        return Err(io::Error::other("The file cannot be copied onto itself."));
    }
    Ok(true)
}

fn concatenate_wildcards(
    shell: &Shell,
    request: &Request,
    destination: &Destination,
    destination_mode: Option<TransferMode>,
    streams: &mut Streams,
) -> io::Result<Option<i32>> {
    let destination_mode =
        destination_mode.or_else(|| request.sources.last().and_then(|item| item.mode));
    for (index, operand) in request.sources.iter().enumerate() {
        let (prefix, _) = filesystem::parent_pattern(&operand.name);
        if !shell.paths.resolve_path(prefix)?.is_dir() {
            streams.write_stdout_line("The system cannot find the path specified.")?;
            return Ok(Some(1));
        }
        let primary = filesystem::expand_operand(&shell.paths, &operand.name, WildcardMode::Dos)?;
        let mut count = 0;
        for path in primary.into_iter().filter(|path| path.is_file()) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            streams.write_stdout_line(&format!("{prefix}{name}"))?;
            let target = destination.for_source(&path, request.options.use_short_names);
            if target.exists() && crate::platform::metadata::same_file(&path, &target)? {
                write_copy_count(streams, count)?;
                streams.write_stderr_line(
                    "The process cannot access the file because it is being used by another process.",
                )?;
                return Ok(Some(1));
            }
            let mut staged = match stage_concatenation(&target) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    write_copy_count(streams, count)?;
                    streams.write_stderr_line("The system cannot find the path specified.")?;
                    return Ok(Some(1));
                }
                Err(error) => return Err(error),
            };
            transfer(
                &mut File::open(&path)?,
                staged.as_file_mut(),
                operand.mode.unwrap_or(TransferMode::Ascii),
            )?;
            // Each later mask is applied to the primary filename using the
            // same substitution rules as a wildcard destination.
            for suffix in &request.sources[index + 1..] {
                let (prefix, mask) = filesystem::parent_pattern(&suffix.name);
                let mapped = filesystem::rename_wildcard(&name, mask);
                let display = format!("{prefix}{mapped}");
                streams.write_stdout_line(&display)?;
                let source = shell.paths.resolve_path(&display)?;
                if source.is_file() {
                    transfer(
                        &mut File::open(source)?,
                        staged.as_file_mut(),
                        suffix.mode.unwrap_or(TransferMode::Ascii),
                    )?;
                }
            }
            finish_concatenation(staged, &target, destination_mode, &request.options)?;
            count += 1;
        }
        if count != 0 {
            write_copy_count(streams, count)?;
            return Ok(Some(0));
        }
    }
    Ok(None)
}

fn concatenate(
    shell: &mut Shell,
    sources: &[Source],
    destination: (&Destination, &str),
    destination_mode: Option<TransferMode>,
    options: &Options,
    first_missing: Option<(usize, &str)>,
    streams: &mut Streams,
) -> ExecutionResult {
    let (destination, destination_operand) = destination;
    let mut overwrite = OverwritePolicy::new(options.overwrite);
    let mut selected = None;
    for (index, source) in sources.iter().enumerate() {
        if first_missing.is_some_and(|(missing, _)| index >= missing) {
            break;
        }
        let discard = source.null_device && matches!(destination, Destination::Directory(_));
        if index != 0
            && source.starts_final_operand
            && !discard
            && !matches!(destination, Destination::File(_))
        {
            // Earlier operands were declined. The final operand now uses
            // the ordinary per-file copy path, including wildcard expansion.
            return copy_files(
                shell,
                &sources[index..],
                (destination, destination_operand),
                destination_mode,
                options,
                true,
                streams,
            );
        }
        let target = destination.for_source(&source.path, options.use_short_names);
        let exists = !discard && target.exists();
        let in_place = is_concat_target(source, &target, exists)?;
        streams.write_stdout_line(&source.display_path)?;
        if exists
            && !in_place
            && !overwrite.allows(streams, || {
                let shown = destination.display(destination_operand, &target);
                format!("Overwrite {shown}? (Yes/No/All): ")
            })?
        {
            continue;
        }
        selected = Some((index, target, in_place, discard));
        break;
    }
    let Some((start, destination_path, in_place, discard)) = selected else {
        if let Some((_, name)) = first_missing {
            streams.write_stdout_line(&format!("{name} "))?;
            write_copy_count(streams, 0)?;
            streams.write_stderr_line("The system cannot find the file specified.")?;
            return shell.complete_with_status(1);
        }
        write_copy_count(streams, 0)?;
        return shell.complete_with_status(0);
    };
    let sources = &sources[start..];
    if discard {
        for (index, source) in sources.iter().enumerate() {
            if index != 0 && !source.null_device {
                streams.write_stdout_line(&source.display_path)?;
            }
            source.transfer_to(&mut io::sink(), source.mode.unwrap_or(TransferMode::Ascii))?;
        }
        write_copy_count(streams, 1)?;
        return shell.complete_with_status(0);
    }
    let resumed_wildcard = start != 0 && sources[0].wildcard_continuation;
    let mut staged = match stage_concatenation(&destination_path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            write_copy_count(streams, 0)?;
            streams.write_stderr_line("The system cannot find the path specified.")?;
            return shell.complete_with_status(1);
        }
        Err(error) => return Err(error),
    };
    let destination_exists = destination_path.exists();
    // Resuming within an expanded wildcard switches the default transfer
    // mode for the remaining inputs. Explicit source modes still apply.
    for (index, source) in sources.iter().enumerate() {
        if index != 0 {
            if is_concat_target(source, &destination_path, destination_exists)? {
                continue;
            }
            streams.write_stdout_line(&source.display_path)?;
        }
        let default_mode = if resumed_wildcard || (index == 0 && in_place) {
            TransferMode::Binary
        } else {
            TransferMode::Ascii
        };
        let mode = source.mode.unwrap_or(default_mode);
        source.transfer_to(staged.as_file_mut(), mode)?;
    }
    finish_concatenation(staged, &destination_path, destination_mode, options)?;
    write_copy_count(streams, 1)?;
    shell.complete_with_status(0)
}

fn stage_concatenation(target: &Path) -> io::Result<tempfile::NamedTempFile> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut builder = tempfile::Builder::new();
    builder.prefix(".batchnix-copy-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    builder.tempfile_in(parent)
}

fn finish_concatenation(
    mut staged: tempfile::NamedTempFile,
    target: &Path,
    destination_mode: Option<TransferMode>,
    options: &Options,
) -> io::Result<()> {
    if destination_mode != Some(TransferMode::Binary) {
        staged.as_file_mut().write_all(&[0x1a])?;
    }
    if let Ok(metadata) = target.metadata() {
        staged.as_file().set_permissions(metadata.permissions())?;
    }
    staged.persist(target).map_err(|error| error.error)?;
    decrypt(target, options)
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
