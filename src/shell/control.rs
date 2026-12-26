//! Runtime evaluation of prepared IF and FOR statements.

use std::fs::File;
use std::io::{self, BufRead, BufReader};

use super::diagnostics::Observation;
use crate::filesystem::{self, WildcardMode};
use crate::io::Streams;
use crate::shell::{ControlFlow, ExecutionResult, Shell};
use crate::syntax::{
    self, Body, Condition, ForKind, PreparedFor, PreparedIf, decode_argument_words,
};

pub(crate) fn conditional(
    shell: &mut Shell,
    command: &PreparedIf<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    let PreparedIf {
        ignore_case,
        negate,
        unary,
        comparison,
    } = command;
    if *ignore_case && !shell.extensions {
        return Err(io::Error::other("IF /I requires command extensions"));
    }
    let unary = unary.as_ref().filter(|(test, _, _)| {
        shell.extensions || matches!(test, Condition::Errorlevel | Condition::Exist)
    });
    let (matched, branch) = if let Some((test, operand, branch)) = unary {
        let operand = shell.expand_late(operand);
        let matched = match test {
            Condition::Errorlevel => shell.errorlevel() >= integer(&operand)?,
            Condition::Exist => {
                let path = operand.trim_matches('"');
                if path.is_empty() {
                    false
                } else {
                    match filesystem::expand_operand(&shell.paths, path, WildcardMode::Dos) {
                        Ok(paths) => !paths.is_empty(),
                        Err(error) if error.kind() == io::ErrorKind::NotADirectory => false,
                        Err(error) => return Err(error),
                    }
                }
            }
            Condition::Defined => shell.lookup_variable(&operand).is_some(),
            Condition::Cmdextversion => 2 >= integer(&operand)?,
        };
        (matched, branch)
    } else {
        let Some((left, cmp, right, branch)) = comparison.as_ref() else {
            return Err(io::Error::other("Invalid IF syntax"));
        };
        let cmp = *cmp;
        if cmp != "==" && !shell.extensions {
            return Err(io::Error::other(
                "Numeric IF comparisons require command extensions",
            ));
        }
        let left = shell.expand_late(left);
        let right = shell.expand_late(right);
        let equal = compare(left, cmp, right, *ignore_case)?;
        (equal, branch)
    };
    if branch.then.source().is_empty() {
        return Err(io::Error::other("IF requires a command"));
    }
    shell.observe(Observation::Condition(matched != *negate));
    if matched != *negate {
        shell.execute_statement(branch.then.statement(), streams)
    } else if let Some(alternative) = &branch.otherwise {
        shell.execute_statement(alternative.statement(), streams)
    } else {
        shell.succeed_preserving_errorlevel()
    }
}

pub(super) fn compare(
    left: String,
    cmp: &str,
    right: String,
    ignore_case: bool,
) -> io::Result<bool> {
    let (left, right) = if ignore_case {
        (left.to_uppercase(), right.to_uppercase())
    } else {
        (left, right)
    };
    let order = match (left.parse::<i64>(), right.parse::<i64>()) {
        (Ok(a), Ok(b)) if cmp != "==" => a.cmp(&b),
        _ => left.cmp(&right),
    };
    Ok(match cmp.to_ascii_uppercase().as_str() {
        "==" | "EQU" => order.is_eq(),
        "NEQ" => !order.is_eq(),
        "LSS" => order.is_lt(),
        "LEQ" => !order.is_gt(),
        "GTR" => order.is_gt(),
        "GEQ" => !order.is_lt(),
        _ => return Err(io::Error::other("Invalid IF comparison")),
    })
}

pub(crate) fn loop_command(
    shell: &mut Shell,
    command: &PreparedFor<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    let kind = command.kind;
    if kind != ForKind::Files && !shell.extensions {
        return Err(io::Error::other("FOR extensions are disabled"));
    }
    let operands = command
        .operands
        .as_ref()
        .map_err(|&error| io::Error::other(error))?;
    let key = operands.key;
    let root = operands.root;
    // Expand the list in `IN (...)` once. Each time the DO command runs,
    // it reads the current loop variable and any delayed `!variables!`.
    let set = shell.expand_late(operands.set);
    let body = &operands.body;
    match kind {
        ForKind::Count => {
            let bounds: Vec<_> = set
                .split([',', ' ', '\t'])
                .filter(|s| !s.is_empty())
                .map(integer)
                .collect::<io::Result<_>>()?;
            let [mut value, step, end] = bounds[..] else {
                return Err(io::Error::other("FOR /L requires start, step, end"));
            };
            if step == 0 {
                return Err(io::Error::other("FOR /L requires a nonzero step"));
            }
            while if step > 0 { value <= end } else { value >= end } {
                let flow =
                    shell.execute_with_for_variable(key, value.to_string(), body, streams)?;
                if !matches!(flow, ControlFlow::Continue) {
                    return Ok(flow);
                }
                let Some(next) = value.checked_add(step) else {
                    break;
                };
                value = next;
            }
        }
        ForKind::Text => {
            let parsed = match TextOptions::parse(&operands.settings) {
                Ok(options) => options,
                Err(error) => {
                    streams.write_stderr_line(&error.to_string())?;
                    return shell.succeed_preserving_errorlevel();
                }
            };
            return for_text(shell, &set, &parsed, key, body, streams);
        }
        ForKind::Recursive => {
            // In `FOR /R !root!`, CMD looks for a directory literally named
            // !root!. If it doesn't exist, the loop runs zero times.
            // See shell.review.expansion.
            let directory = shell.paths.resolve_path(root)?;
            if !directory.is_dir() {
                return Ok(ControlFlow::Continue);
            }
            let patterns: Vec<_> = syntax::for_words(&set)
                .map(|raw| raw.decode())
                .map(|word| {
                    let mask = filesystem::has_wildcards(&word)
                        .then(|| filesystem::Wildcard::new(&word, WildcardMode::Dos));
                    (word, mask)
                })
                .collect();
            // The loop body can create files in a directory we haven't visited yet.
            // Read each directory when we reach it so those files show up.
            let flow = filesystem::walk_until(&directory, |_| true, &mut |path, listing| {
                for (word, mask) in &patterns {
                    let files = match mask {
                        Some(mask) => listing.matches(mask)?,
                        None => vec![path.join(word)],
                    };
                    for file in files {
                        if mask.is_some() && !file.is_file() {
                            continue;
                        }
                        let value = shell.paths.display_path(&file);
                        let flow = shell.execute_with_for_variable(key, value, body, streams)?;
                        if !matches!(flow, ControlFlow::Continue) {
                            return Ok(Some(flow));
                        }
                    }
                }
                Ok(None)
            })?;
            return Ok(flow.unwrap_or(ControlFlow::Continue));
        }
        ForKind::Files | ForKind::Directories => {
            let mut values = Vec::new();
            for raw in syntax::for_words(&set) {
                let word = raw.decode();
                if filesystem::has_wildcards(&word) {
                    let (prefix, _) = filesystem::parent_pattern(&word);
                    for path in filesystem::expand_operand(&shell.paths, &word, WildcardMode::Dos)?
                    {
                        if path.is_dir() == (kind == ForKind::Directories) {
                            values.push(format!(
                                "{prefix}{}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            ));
                        }
                    }
                } else {
                    // In a batch file, %%I keeps the quotes and %%~I removes them.
                    values.push(syntax::unescape_carets(raw.source()).into_owned());
                }
            }
            for value in values {
                let flow = shell.execute_with_for_variable(key, value, body, streams)?;
                if !matches!(flow, ControlFlow::Continue) {
                    return Ok(flow);
                }
            }
        }
        ForKind::Unsupported(flag) => {
            return Err(io::Error::other(format!(
                "Unsupported FOR option {}",
                flag.to_ascii_lowercase()
            )));
        }
    }
    Ok(ControlFlow::Continue)
}

fn integer(value: &str) -> io::Result<i32> {
    value
        .parse()
        .map_err(|_| io::Error::other(format!("Invalid integer: {value}")))
}

fn for_text(
    shell: &mut Shell,
    set: &str,
    options: &TextOptions,
    key: char,
    body: &Body<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    let set = set.trim();
    let command_quote = if options.usebackq { '`' } else { '\'' };
    let literal_quote = if options.usebackq { '\'' } else { '"' };
    let mut scratch = Vec::new();
    let mut execute =
        |reader: &mut dyn BufRead, lossy: bool, shell: &mut Shell, streams: &mut Streams| {
            // FOR /F counts blank lines and comments toward SKIP.
            // Start counting again at the beginning of each file.
            let mut skip = options.skip;
            loop {
                scratch.clear();
                if reader.read_until(b'\n', &mut scratch)? == 0 {
                    return Ok(ControlFlow::Continue);
                }
                // A literal FOR /F string and captured shell text are already
                // UTF-8. Apply an explicit CHCP only to bytes read from files.
                let page = shell
                    .console_code_page
                    .load(std::sync::atomic::Ordering::Relaxed);
                let text = if lossy {
                    String::from_utf8_lossy(&scratch)
                } else if page != 0 {
                    crate::io::encoding::decode(page, &scratch)
                } else {
                    match std::str::from_utf8(&scratch) {
                        Ok(text) => std::borrow::Cow::Borrowed(text),
                        Err(_) => std::borrow::Cow::Owned(
                            scratch
                                .iter()
                                .copied()
                                .map(crate::io::oem437::decode_byte)
                                .collect(),
                        ),
                    }
                };
                let line = text
                    .strip_suffix('\n')
                    .map_or(&*text, |line| line.strip_suffix('\r').unwrap_or(line));
                if skip != 0 {
                    skip -= 1;
                } else if let Some(values) = options.values(line, key) {
                    let flow = shell.execute_with_for_variables(values, body, streams)?;
                    if !matches!(flow, ControlFlow::Continue) {
                        return Ok(flow);
                    }
                }
            }
        };
    if let Some(command) = set
        .strip_prefix(command_quote)
        .and_then(|tail| tail.strip_suffix(command_quote))
    {
        let reader = shell.capture_command_stdout(&syntax::unescape_carets(command), streams)?;
        return execute(&mut BufReader::new(reader), true, shell, streams);
    }
    if let Some(literal) = set
        .strip_prefix(literal_quote)
        .and_then(|tail| tail.strip_suffix(literal_quote))
    {
        return execute(&mut literal.as_bytes(), true, shell, streams);
    }
    for arg in decode_argument_words(set) {
        let path = shell.paths.resolve_path(&arg)?;
        let file = File::open(path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(
                    error.kind(),
                    format!("The system cannot find the file {arg}."),
                )
            } else {
                error
            }
        })?;
        let mut reader = BufReader::new(file);
        let flow = execute(&mut reader, false, shell, streams)?;
        if !matches!(flow, ControlFlow::Continue) {
            return Ok(flow);
        }
    }
    Ok(ControlFlow::Continue)
}

struct TextOptions {
    eol: char,
    delimiters: String,
    skip: usize,
    tokens: Vec<usize>,
    remainder: bool,
    usebackq: bool,
}

impl TextOptions {
    fn parse(text: &str) -> io::Result<Self> {
        let mut options = Self {
            eol: ';',
            delimiters: " \t".into(),
            skip: 0,
            tokens: vec![1],
            remainder: false,
            usebackq: false,
        };
        let mut rest = text.trim_start();
        while !rest.is_empty() {
            let lowercase = rest.to_ascii_lowercase();
            if let Some(delimiters) = lowercase.strip_prefix("delims=") {
                // Only trailing whitespace is part of the delimiter set.
                // In "delims= ," the comma starts another (invalid) option.
                let end = delimiters
                    .trim_end()
                    .find(char::is_whitespace)
                    .unwrap_or(delimiters.len());
                options.delimiters = rest[7..7 + end].into();
                rest = rest[7 + end..].trim_start();
                continue;
            }
            let (option, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let lower = option.to_ascii_lowercase();
            if lower == "usebackq" {
                options.usebackq = true;
            } else if let Some(value) = lower.strip_prefix("skip=") {
                options.skip = value
                    .parse()
                    .map_err(|_| io::Error::other("Invalid FOR /F skip count"))?;
            } else if let Some(value) = option.get(4..).filter(|_| lower.starts_with("eol=")) {
                options.eol = value
                    .chars()
                    .next()
                    .ok_or_else(|| io::Error::other("Missing FOR /F eol character"))?;
            } else if let Some(value) = lower.strip_prefix("tokens=") {
                options.tokens.clear();
                for token in value.split(',') {
                    let (token, star) = token
                        .strip_suffix('*')
                        .map_or((token, false), |n| (n, true));
                    options.remainder |= star;
                    if token.is_empty() {
                        continue;
                    }
                    let (start, end) = token.split_once('-').unwrap_or((token, token));
                    let (start, end) = (integer(start)?, integer(end)?);
                    if !(1..=31).contains(&start) || !(start..=31).contains(&end) {
                        return Err(io::Error::other("FOR /F token number out of range"));
                    }
                    options.tokens.extend((start as usize)..=(end as usize));
                }
                options.tokens.sort_unstable();
                options.tokens.dedup();
            } else {
                return Err(io::Error::other(format!(
                    "{rest}\" was unexpected at this time."
                )));
            }
            rest = tail.trim_start();
        }
        Ok(options)
    }

    fn values(&self, mut line: &str, first: char) -> Option<Vec<(char, String)>> {
        let split = |ch| self.delimiters.contains(ch);
        line = line.trim_start_matches(split);
        if line.is_empty() || line.starts_with(self.eol) {
            return None;
        }
        // For `tokens=1,*`, split off the first field and keep the rest of
        // the line together. Splitting every word would lose the spacing.
        let mut fields = [""; 31];
        for field in &mut fields[..self.tokens.last().copied().unwrap_or(0)] {
            let end = line.find(split).unwrap_or(line.len());
            *field = &line[..end];
            line = line[end..].trim_start_matches(split);
        }
        let mut values = self
            .tokens
            .iter()
            .map(|&n| fields[n - 1])
            .chain(self.remainder.then_some(line))
            .peekable();
        if values.peek().is_none_or(|value| value.is_empty()) {
            return None;
        }
        Some(
            values
                .enumerate()
                .filter_map(|(index, value)| {
                    char::from_u32(first as u32 + index as u32).map(|key| (key, value.to_owned()))
                })
                .collect(),
        )
    }
}
