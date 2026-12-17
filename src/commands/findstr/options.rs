//! FINDSTR switches precede the first positional operand.

use std::io::{self, Write};

use super::{is_switch_unless_existing_path, write_line};

#[derive(Default)]
pub(super) struct Request {
    pub ignore_case: bool,
    pub invert_match: bool,
    pub number_lines: bool,
    pub byte_offsets: bool,
    pub match_whole_line: bool,
    pub match_line_start: bool,
    pub match_line_end: bool,
    pub literal_mode_override: Option<bool>,
    pub filenames_only: bool,
    pub recursive: bool,
    pub skip_binary: bool,
    pub include_offline: bool,
    pub quiet_unicode: bool,
    pub color: Option<u8>,
    pub directories: Vec<String>,
    pub patterns: Vec<(String, bool)>,
    pub pattern_file: Option<String>,
    pub file_list: Option<String>,
    pub files: Vec<String>,
}

pub(super) enum Error {
    Io(io::Error),
    InvalidColor,
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl Request {
    pub(super) fn parse(
        arguments: crate::syntax::ArgumentTail<'_>,
        diagnostic: &mut impl Write,
    ) -> Result<Self, Error> {
        let mut request = Self::default();
        let mut positional = false;
        for raw in arguments.words() {
            let arg = raw.decode();
            // FINDSTR scans joined flags character by character. A second
            // slash produces a warning, but flags after it still apply.
            // A colon starts a payload which may itself contain slashes.
            let key = arg.split_once(':').map_or(arg.as_str(), |(key, _)| key);
            if !positional
                && raw.source().starts_with('/')
                && let Some((prefix, _)) = key.rsplit_once('/')
                && !prefix.is_empty()
                && crate::commands::compact::group(key, |part| {
                    part.chars().all(|c| "IVNORLXBEMSPCAFDGQ".contains(c))
                })
            {
                request.parse_flags(&prefix[1..], diagnostic)?;
                ignored(diagnostic, "//")?;
                request.parse_switch(&arg[prefix.len()..], diagnostic)?;
                continue;
            }
            let has_switch_operand = arg
                .strip_prefix('/')
                .and_then(|tail| tail.split_once(':'))
                .is_some_and(|(name, _)| !name.contains(['/', '\\']));
            if !positional && (has_switch_operand || is_switch_unless_existing_path(&arg)) {
                request.parse_switch(&arg, diagnostic)?;
                continue;
            }
            let first = !positional;
            positional = true;
            if first && request.patterns.is_empty() && request.pattern_file.is_none() {
                request.patterns.extend(
                    arg.split_ascii_whitespace()
                        .map(|pattern| (pattern.to_owned(), false)),
                );
            } else {
                request.files.push(arg);
            }
        }
        if request.patterns.is_empty() && request.pattern_file.is_none() {
            return Err(io::Error::other("FINDSTR: Bad command line").into());
        }
        Ok(request)
    }

    fn parse_switch(&mut self, argument: &str, diagnostic: &mut impl Write) -> Result<(), Error> {
        let upper = argument.to_ascii_uppercase();
        if let Some((switch, value)) = argument.split_once(':') {
            match &upper[..switch.len()] {
                "/C" => {
                    if value.is_empty() {
                        return Err(io::Error::other("FINDSTR: Argument missing after /C").into());
                    }
                    self.patterns.push((value.to_owned(), true));
                }
                "/F" | "/G" if value.is_empty() => {
                    return Err(io::Error::other(format!(
                        "FINDSTR: Argument missing after {switch}"
                    ))
                    .into());
                }
                "/F" => self.file_list = Some(value.to_owned()),
                "/G" => self.pattern_file = Some(value.to_owned()),
                "/D" => {
                    self.directories = value
                        .split(';')
                        .filter(|part| !part.is_empty())
                        .map(str::to_owned)
                        .collect();
                }
                "/A" => {
                    let digits = value.bytes().take_while(u8::is_ascii_hexdigit).count();
                    if digits == 0 {
                        return Err(Error::InvalidColor);
                    }
                    let attributes = &value[digits.saturating_sub(2)..digits];
                    self.color = u8::from_str_radix(attributes, 16).ok();
                    return self.parse_flags(&value[digits..], diagnostic);
                }
                "/Q" if value.eq_ignore_ascii_case("u") => self.quiet_unicode = true,
                "/Q" => {
                    let error = if value.is_empty() {
                        "FINDSTR: Argument missing after /Q"
                    } else {
                        "FINDSTR: Error - invalid quiet mode flag."
                    };
                    return Err(io::Error::other(error).into());
                }
                _ => ignored(diagnostic, argument)?,
            }
            return Ok(());
        }
        if matches!(upper.as_str(), "/OFF" | "/OFFLINE") {
            self.include_offline = true;
            return Ok(());
        }
        self.parse_flags(&argument[1..], diagnostic)
    }

    fn parse_flags(&mut self, flags: &str, diagnostic: &mut impl Write) -> Result<(), Error> {
        for flag in flags.chars() {
            match flag.to_ascii_uppercase() {
                'I' => self.ignore_case = true,
                'V' => self.invert_match = true,
                'N' => self.number_lines = true,
                'O' => self.byte_offsets = true,
                'R' | 'L' => {
                    let literal = flag.eq_ignore_ascii_case(&'L');
                    if self
                        .literal_mode_override
                        .is_some_and(|previous| previous != literal)
                    {
                        return Err(io::Error::other("Specify only /L or /R.").into());
                    }
                    self.literal_mode_override = Some(literal);
                }
                'X' => self.match_whole_line = true,
                'B' => self.match_line_start = true,
                'E' => self.match_line_end = true,
                'M' => self.filenames_only = true,
                'S' => self.recursive = true,
                'P' => self.skip_binary = true,
                _ => ignored(diagnostic, &format!("/{flag}"))?,
            }
        }
        Ok(())
    }
}

fn ignored(diagnostic: &mut impl Write, switch: &str) -> io::Result<()> {
    write_line(diagnostic, format_args!("FINDSTR: {switch} ignored"))
}
