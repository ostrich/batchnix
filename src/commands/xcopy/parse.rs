//! XCOPY accepts adjacent slash switches and runs of single-letter flags.
//! Validate the whole command line before touching either file tree.

use std::collections::HashSet;

use super::{Options, Request};
use crate::calendar::FileDate;
use crate::commands::compact::{self, Argument};
use crate::shell::Shell;
use crate::syntax::{ArgumentTail, strip_outer_quotes, unescape_carets};

const COUNT_ERROR: &str = "Invalid number of parameters";

// See xcopy-torture.switches.date-slashes and .numeric.
// A slash before a digit belongs to the current token, even when the
// result is not a valid date. /EXCLUDE: can contain arbitrary Unix paths.
fn split_switch(word: &str) -> (&str, &str) {
    if word
        .get(..9)
        .is_some_and(|s| s.eq_ignore_ascii_case("/EXCLUDE:"))
    {
        return (word, "");
    }
    // See xcopy-torture.switches.empty-duplicate.
    // In //Q the second slash is itself a flag in the group. This
    // makes /Q//Q two errors (an invalid slash and a repeated Q).
    if word == "///" {
        return ("//", "");
    }
    let mut start = usize::from(word.starts_with("//"));
    while let Some(offset) = compact::next_slash(&word[start..]) {
        start += offset;
        if !word
            .as_bytes()
            .get(start + 1)
            .is_some_and(u8::is_ascii_digit)
        {
            return word.split_at(start);
        }
    }
    (word, "")
}

// Parse all flags before honoring help. In xcopy-torture.switches.help-group,
// the repeated Q in /?QQ takes precedence over the question mark.
pub(in crate::commands) fn has_help(tail: ArgumentTail<'_>) -> bool {
    arguments(tail).is_ok_and(|(switches, _)| switches.seen.contains("?"))
}

pub(super) fn request(shell: &Shell, tail: ArgumentTail<'_>) -> Result<Request, String> {
    let (mut switches, names) = arguments(tail)?;
    if shell.in_batch() && !switches.seen.contains("-Y") {
        switches.options.overwrite = true;
    }
    let mut names = names.into_iter();
    Ok(Request {
        source: names.next().ok_or(COUNT_ERROR)?,
        destination: names.next().unwrap_or_else(|| ".".into()),
        options: switches.options,
    })
}

fn arguments(tail: ArgumentTail<'_>) -> Result<(Switches, Vec<String>), String> {
    let mut switches = Switches::default();
    let mut names = Vec::new();
    for part in compact::scan_with(tail, split_switch) {
        match part {
            Argument::Operand(_) => names.push(part.decode()),
            Argument::Switch(raw) => switches.parse(raw, &part.decode())?,
        }
    }
    if names.len() > 2 {
        return Err(COUNT_ERROR.into());
    }
    if let Some(message) = switches.error.take() {
        return Err(message);
    }
    Ok((switches, names))
}

fn minimum_date(value: &str) -> Option<FileDate> {
    let mut fields = value.split(['-', '/']);
    let mut field = || {
        let digits = fields.next()?;
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u32>().ok()
    };
    let month = field()?;
    let day = field()?;
    // XCOPY interprets short years in the range 1980 through 2079.
    let year = match field()? {
        y @ 0..=79 => 2000 + y,
        y @ 80..=99 => 1900 + y,
        y @ 1601..=30827 => y,
        _ => return None,
    };
    if fields.next().is_some() {
        return None;
    }
    FileDate::new(year as i32, month.try_into().ok()?, day.try_into().ok()?)
}

#[derive(Default)]
struct Switches {
    options: Options,
    seen: HashSet<String>,
    error: Option<String>,
}

impl Switches {
    fn parse(&mut self, raw: &str, argument: &str) -> Result<(), String> {
        let name = &argument[1..];
        let upper = name.to_ascii_uppercase();
        if let Some(value) = upper.strip_prefix("D:") {
            if let Some(date) = minimum_date(value)
                && self.options.minimum_date.is_none()
            {
                self.options.minimum_date = Some(date);
                return Ok(());
            }
            return self.invalid(name);
        }
        if upper.starts_with("EXCLUDE:") {
            if !self.seen.insert("EXCLUDE".into()) {
                return self.invalid(name);
            }
            let raw = unescape_carets(strip_outer_quotes(raw));
            let payload = raw.split_once(':').map_or("", |(_, payload)| payload);
            self.options.exclusion_files.extend(
                payload
                    .split('+')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            );
            return Ok(());
        }

        // G and J are standalone switches. A word containing either is
        // diagnosed intact, as are unknown negative and valued switches.
        if name.len() > 1
            && !matches!(upper.as_str(), "COMPRESS" | "SPARSE" | "NOCLONE")
            && upper
                .trim_start_matches('/')
                .bytes()
                .all(|b| (b.is_ascii_uppercase() || b == b'?') && !matches!(b, b'G' | b'J'))
        {
            for i in 0..name.len() {
                self.flag(&upper[i..i + 1], &name[i..i + 1])?;
            }
            return Ok(());
        }
        self.flag(&upper, name)
    }

    fn flag(&mut self, key: &str, spelling: &str) -> Result<(), String> {
        // Track explicit switches separately from their effects. For
        // example, /E implies recursion but /E/S is still valid.
        if !self.seen.insert(key.to_owned()) {
            if key == "D" {
                return Err(COUNT_ERROR.into());
            }
            return self.invalid(spelling);
        }
        match key {
            "?" => (),
            "S" => self.options.recursive = true,
            "E" => {
                self.options.empty_directories = true;
                self.options.recursive = true;
            }
            "I" => self.options.assume_directory_destination = true,
            "-I" => self.options.assume_file_destination = true,
            "Y" => self.options.overwrite = true,
            "-Y" => self.options.overwrite = false,
            "L" => self.options.list_only = true,
            "Q" => self.options.quiet = true,
            "D" => self.options.copy_newer_only = true,
            "U" => self.options.update_only = true,
            "T" => {
                self.options.tree_only = true;
                self.options.recursive = true;
            }
            "F" => self.options.full_names = true,
            "H" => self.options.include_hidden = true,
            "K" => self.options.preserve_readonly = true,
            "R" => self.options.overwrite_readonly = true,
            "V" => self.options.verify = true,
            "C" => self.options.ignore_errors = true,
            "W" => self.options.wait = true,
            "P" => self.options.prompt = true,
            "B" => self.options.preserve_link = true,
            "N" => self.options.use_short_names = true,
            "Z" => self.options.restartable = true,
            "COMPRESS" => self.options.compress = true,
            "G" => self.options.allow_decrypted = true,
            "J" => self.options.unbuffered = true,
            "SPARSE" => self.options.sparse = true,
            "-SPARSE" => self.options.force_dense_copy = true,
            "NOCLONE" => self.options.no_clone = true,
            "A" | "M" => {
                self.options.archive_only = true;
                self.options.clear_archive = key == "M";
            }
            "O" => self.options.owner = true,
            "X" => {
                self.options.owner = true;
                self.options.audit = true;
            }
            _ => return self.invalid(spelling),
        }
        Ok(())
    }

    fn invalid(&mut self, spelling: &str) -> Result<(), String> {
        // Compare xcopy-torture.switches.case and .two-invalid. The first
        // error preserves the flag’s case. A second becomes a count error.
        if self.error.is_some() {
            return Err(COUNT_ERROR.into());
        }
        let upper = spelling.to_ascii_uppercase();
        let kind = if upper.starts_with(['A', 'E', 'M', 'P', 'S', 'V', 'W'])
            || upper.starts_with("D:") && upper.len() > 2
        {
            "parameter"
        } else {
            "switch"
        };
        self.error = Some(format!("Invalid {kind} - /{spelling}"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_switches_follow_the_same_grouping_rules_as_letters() {
        for (input, error) in [
            ("/l//q", "Invalid switch - //"),
            ("/l///", "Invalid switch - //"),
            ("/l/q//q", COUNT_ERROR),
            ("/l//bogus", "Invalid switch - //bogus"),
            ("/l//q/9", "Invalid switch - //q/9"),
            ("/l//sparse", COUNT_ERROR),
        ] {
            assert_eq!(
                arguments(ArgumentTail::new(input)).err().as_deref(),
                Some(error),
                "{input}"
            );
        }
    }

    #[test]
    fn dates_use_windows_years_and_calendar_limits() {
        for (value, year) in [
            ("1/1/79", 2079),
            ("1-1-80", 1980),
            ("1/1-00", 2000),
            ("1-1-1601", 1601),
            ("1-1-30827", 30827),
        ] {
            assert_eq!(minimum_date(value), FileDate::new(year, 1, 1));
        }
        for value in [
            "",
            "1-1-100",
            "1-1-1600",
            "1-1-30828",
            "2-29-23",
            "1-1-20-1",
        ] {
            assert_eq!(minimum_date(value), None);
        }
    }
}
