//! ROBOCOPY command-line options and selection operands.

use super::space::Floor;
use crate::calendar::{self, Date};
use crate::filesystem::{PathPattern, ShellPaths};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Recursion {
    Root,
    NonEmpty,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Move {
    None,
    Files,
    Tree,
}

pub(super) struct Metadata {
    pub(super) data: bool,
    pub(super) attributes: bool,
    pub(super) times: bool,
    pub(super) skip_streams: bool,
    pub(super) extended: bool,
    pub(super) security: bool,
}

impl Metadata {
    fn parse(flags: &str) -> Option<Self> {
        flags
            .chars()
            .all(|flag| "DATXE".contains(flag) || cfg!(windows) && flag == 'S')
            .then(|| Self {
                data: flags.contains('D'),
                attributes: flags.contains('A'),
                times: flags.contains('T'),
                skip_streams: flags.contains('X'),
                security: flags.contains('S'),
                extended: flags.contains('E'),
            })
    }
}

pub(super) struct Log {
    pub(super) path: String,
    pub(super) append: bool,
    pub(super) unicode: bool,
}

pub(super) struct Request {
    pub(super) source: String,
    pub(super) destination: String,
    pub(super) masks: Vec<PathPattern>,
    pub(super) exclude_files: Vec<PathPattern>,
    pub(super) exclude_dirs: Vec<PathPattern>,
    pub(super) recursion: Recursion,
    pub(super) levels: usize,
    pub(super) purge: bool,
    #[cfg(windows)]
    pub(super) mirror: bool,
    pub(super) moving: Move,
    pub(super) file_metadata: Metadata,
    pub(super) dir_metadata: Metadata,
    pub(super) min_size: Option<u64>,
    pub(super) max_size: Option<u64>,
    pub(super) min_age: Option<Date>,
    pub(super) max_age: Option<Date>,
    pub(super) min_access: Option<Date>,
    pub(super) max_access: Option<Date>,
    pub(super) retries: u64,
    pub(super) wait: u64,
    pub(super) flags: Vec<String>,
    pub(super) log: Option<Log>,
    pub(super) save: Option<String>,
    pub(super) job_options: Vec<String>,
    pub(super) hours: Option<Hours>,
    pub(super) floor: Option<Floor>,
    pub(super) gap_ms: Option<u32>,
    pub(super) threads: Option<usize>,
    pub(super) include_attributes: u32,
    pub(super) exclude_attributes: u32,
    pub(super) add_attributes: u32,
    pub(super) remove_attributes: u32,
    pub(super) reset_archive: bool,
}

pub(super) struct Hours(u32, u32);

impl Hours {
    fn parse(value: &str) -> Option<Self> {
        fn time(text: &str) -> Option<u32> {
            if text.len() != 4 || !text.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let value = text.parse::<u32>().ok()?;
            (value < 2400 && value % 100 < 60).then_some(value)
        }
        let (start, end) = value.split_once('-')?;
        Some(Self(time(start)?, time(end)?))
    }

    fn allows(&self, now: u32) -> bool {
        if self.0 <= self.1 {
            (self.0..=self.1).contains(&now)
        } else {
            now >= self.0 || now <= self.1
        }
    }

    pub(super) fn option(&self) -> String {
        format!("/RH:{:04}-{:04}", self.0, self.1)
    }
}

pub(super) enum ParseError {
    InvalidParameter { index: usize, argument: String },
    Message(String),
}

impl From<String> for ParseError {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

impl From<&str> for ParseError {
    fn from(message: &str) -> Self {
        Self::Message(message.into())
    }
}

impl Request {
    pub(super) fn wait_for_hours(
        &self,
        interrupt: crate::platform::interrupt::Cancellation<'_>,
    ) -> std::io::Result<()> {
        if let Some(hours) = &self.hours {
            loop {
                // Re-read local time after each minute, including across DST changes.
                let now = calendar::now();
                if hours.allows(now.hour() as u32 * 100 + now.minute() as u32) {
                    break;
                }
                interrupt.wait(std::time::Duration::from_secs((60 - now.second()) as u64))?;
            }
        }
        Ok(())
    }

    pub(super) fn flag(&self, value: &str) -> bool {
        self.flags.iter().any(|flag| flag == value)
    }

    pub(super) fn parse(paths: &ShellPaths, layers: Vec<Vec<String>>) -> Result<Self, ParseError> {
        let mut request = Self {
            source: String::new(),
            destination: String::new(),
            masks: Vec::new(),
            exclude_files: Vec::new(),
            exclude_dirs: Vec::new(),
            recursion: Recursion::Root,
            levels: usize::MAX,
            purge: false,
            #[cfg(windows)]
            mirror: false,
            moving: Move::None,
            file_metadata: Metadata::parse("DAT").unwrap(),
            dir_metadata: Metadata::parse("DA").unwrap(),
            min_size: None,
            max_size: None,
            min_age: None,
            max_age: None,
            min_access: None,
            max_access: None,
            retries: 1_000_000,
            wait: 30,
            flags: Vec::new(),
            log: None,
            save: None,
            job_options: Vec::new(),
            hours: None,
            floor: None,
            gap_ms: None,
            threads: None,
            include_attributes: 0,
            exclude_attributes: 0,
            add_attributes: 0,
            remove_attributes: 0,
            reset_archive: false,
        };
        for arguments in layers {
            request.parse_layer(paths, arguments)?;
        }
        if request.threads.is_some() && request.gap_ms.is_some() {
            return Err("/IPG cannot be used with /MT".into());
        }
        if request.floor.is_some() && (request.threads.is_some() || request.flag("/Z")) {
            return Err("The /LFSM option cannot be used with the /MT or /EFSRAW options.".into());
        }
        let save_only = request.save.is_some() && request.flag("/QUIT");
        if (request.source.is_empty() || request.destination.is_empty()) && !save_only {
            return Err(if request.source.is_empty() {
                "No Source Directory Specified.".into()
            } else {
                "No Destination Directory Specified.".into()
            });
        }
        if request.flag("/SECFIX") && !request.file_metadata.security {
            return Err("/SECFIX requires a security copy mask".into());
        }
        if request.masks.is_empty() {
            request
                .masks
                .push(PathPattern::new(paths, "*.*".into()).map_err(|e| e.to_string())?);
        }
        Ok(request)
    }

    fn parse_layer(
        &mut self,
        paths: &ShellPaths,
        arguments: Vec<String>,
    ) -> Result<(), ParseError> {
        let request = self;
        let total = arguments.len();
        let mut args = arguments.into_iter().peekable();
        // Each job file and the command line can specify their own source
        // and destination. Collect the file masks that follow each pair.
        let mut source_set = false;
        let mut destination_set = false;
        while let Some(arg) = args.next() {
            if !switch(&arg) {
                if !source_set {
                    request.source = arg;
                    source_set = true;
                } else if !destination_set {
                    request.destination = arg;
                    destination_set = true;
                } else {
                    request
                        .masks
                        .push(PathPattern::new(paths, arg).map_err(|e| e.to_string())?);
                }
                continue;
            }
            let (name, value) = arg.split_once(':').unwrap_or((&arg, ""));
            let upper = name.to_ascii_uppercase();
            // Mask lists consume extra arguments. The remaining length
            // gives the one-based position even after /XF, /XD and /IF.
            let index = total - args.len();
            let invalid = || ParseError::InvalidParameter {
                index,
                argument: arg.clone(),
            };
            if name[1..].contains('/') {
                return Err(invalid());
            }
            if arg.contains(':')
                && !matches!(
                    upper.as_str(),
                    "/SD"
                        | "/DD"
                        | "/SAVE"
                        | "/RH"
                        | "/LFSM"
                        | "/IPG"
                        | "/MT"
                        | "/IA"
                        | "/XA"
                        | "/A+"
                        | "/A-"
                        | "/LEV"
                        | "/COPY"
                        | "/DCOPY"
                        | "/MIN"
                        | "/MAX"
                        | "/MINAGE"
                        | "/MAXAGE"
                        | "/MINLAD"
                        | "/MAXLAD"
                        | "/R"
                        | "/W"
                        | "/LOG"
                        | "/LOG+"
                        | "/UNILOG"
                        | "/UNILOG+"
                )
            {
                return Err(invalid());
            }
            let number = || value.parse::<u64>().map_err(|_| invalid());
            let date = || {
                let days = number()?;
                if days < 1900 {
                    calendar::days_from_today(-(days as i64)).ok_or_else(invalid)
                } else {
                    Date::strptime("%Y%m%d", value).map_err(|_| invalid())
                }
            };

            if !matches!(
                upper.as_str(),
                "/SD" | "/DD" | "/IF" | "/XF" | "/XD" | "/SAVE" | "/QUIT" | "/NOSD" | "/NODD"
            ) {
                request.job_options.push(arg.clone());
            }
            match upper.as_str() {
                "/SD" if !value.is_empty() => {
                    request.source = value.into();
                    source_set = true;
                }
                "/DD" if !value.is_empty() => {
                    request.destination = value.into();
                    destination_set = true;
                }
                "/NOSD" => request.source.clear(),
                "/NODD" => request.destination.clear(),
                "/SAVE" if !value.is_empty() => request.save = Some(value.into()),
                "/LFSM" => {
                    request.floor =
                        Some(Floor::parse(arg.contains(':').then_some(value)).ok_or_else(invalid)?);
                }
                "/IPG" => request.gap_ms = Some(value.parse().map_err(|_| invalid())?),
                "/RH" => request.hours = Some(Hours::parse(value).ok_or_else(invalid)?),
                "/MT" => {
                    request.threads = Some(if arg.contains(':') {
                        value
                            .parse()
                            .ok()
                            .filter(|count| (1..=128).contains(count))
                            .ok_or_else(invalid)?
                    } else {
                        8
                    });
                }
                "/A" | "/M" if value.is_empty() => {
                    request.include_attributes = parse_attributes("A", false).unwrap();
                    request.reset_archive = upper == "/M";
                }
                "/IA" | "/XA" | "/A+" | "/A-" if !value.is_empty() => {
                    let flags = parse_attributes(value, matches!(upper.as_str(), "/A+" | "/A-"))
                        .ok_or_else(invalid)?;
                    match upper.as_str() {
                        "/IA" => request.include_attributes = flags,
                        "/XA" => request.exclude_attributes = flags,
                        "/A+" => request.add_attributes = flags,
                        _ => request.remove_attributes = flags,
                    }
                }
                "/S" if request.recursion != Recursion::All => {
                    request.recursion = Recursion::NonEmpty
                }
                "/S" => {}
                "/E" => request.recursion = Recursion::All,
                "/LEV" => request.levels = usize::try_from(number()?).map_err(|_| invalid())?,
                "/PURGE" => request.purge = true,
                "/MIR" => {
                    #[cfg(windows)]
                    {
                        request.mirror = true;
                    }
                    request.recursion = Recursion::All;
                    request.purge = true;
                }
                "/MOV" if request.moving != Move::Tree => request.moving = Move::Files,
                "/MOV" => {}
                "/MOVE" => request.moving = Move::Tree,
                #[cfg(windows)]
                "/SEC" if value.is_empty() => {
                    request.file_metadata = Metadata::parse("DATS").unwrap()
                }
                #[cfg(windows)]
                "/SECFIX" if value.is_empty() => request.flags.push(upper),
                "/COPY" | "/DCOPY" if !value.is_empty() => {
                    let mask = Metadata::parse(&value.to_ascii_uppercase())
                        .ok_or_else(|| unsupported(&arg))?;
                    if upper == "/COPY" {
                        if mask.extended {
                            return Err(invalid());
                        }
                        request.file_metadata = mask;
                    } else if mask.security {
                        return Err(invalid());
                    } else {
                        request.dir_metadata = mask;
                    }
                }
                "/NOCOPY" => request.file_metadata = Metadata::parse("").unwrap(),
                "/NODCOPY" => request.dir_metadata = Metadata::parse("").unwrap(),
                "/MIN" => request.min_size = Some(number()?),
                "/MAX" => request.max_size = Some(number()?),
                "/MINAGE" => request.min_age = Some(date()?),
                "/MAXAGE" => request.max_age = Some(date()?),
                "/MINLAD" => request.min_access = Some(date()?),
                "/MAXLAD" => request.max_access = Some(date()?),
                "/R" => request.retries = number()?,
                "/W" => request.wait = number()?,
                "/XF" | "/XD" | "/IF" => {
                    let target = match upper.as_str() {
                        "/XF" => &mut request.exclude_files,
                        "/XD" => &mut request.exclude_dirs,
                        _ => &mut request.masks,
                    };
                    while args.peek().is_some_and(|next| !switch(next)) {
                        target.push(
                            PathPattern::new(paths, args.next().unwrap())
                                .map_err(|e| e.to_string())?,
                        );
                    }
                }
                "/LOG" | "/LOG+" | "/UNILOG" | "/UNILOG+" if !value.is_empty() => {
                    request.log = Some(Log {
                        path: value.into(),
                        append: upper.ends_with('+'),
                        unicode: upper.starts_with("/UNI"),
                    });
                }
                flag if !arg.contains(':') && simple_flag(&flag[1..]) => {
                    request.flags.push(upper);
                }
                _ => return Err(invalid()),
            }
        }
        Ok(())
    }
}

fn unsupported(arg: &str) -> String {
    format!("Unsupported parameter: \"{arg}\"")
}

fn simple_flag(flag: &str) -> bool {
    [
        "Z", "256", "FAT", "PF", "L", "CREATE", "TIMFIX", "XC", "XN", "XO", "XX", "XL", "IS", "IT",
        "FFT", "DST", "XJ", "XJD", "XJF", "SL", "X", "V", "TS", "FP", "BYTES", "NS", "NC", "NFL",
        "NDL", "NP", "NJH", "NJS", "TEE", "UNICODE", "QUIT",
    ]
    .contains(&flag)
}

// ROBOCOPY consumes one switch per argument. Keep malformed joins
// (including /L/R:0) in the option parser even after /XF, /XD or /IF.
// Those lists must stop before the invalid token, just like a valid one.
fn switch(arg: &str) -> bool {
    // Never lose list-only mode to a coincidental /l directory, even
    // while collecting masks for /XF or /XD. Reject /L/... as a unit.
    let name = arg
        .strip_prefix('/')
        .and_then(|rest| rest.split(['/', ':']).next());
    name.is_some_and(|name| name.eq_ignore_ascii_case("L"))
        || crate::commands::options::is_switch(arg)
}

fn parse_attributes(value: &str, writing: bool) -> Option<u32> {
    use crate::platform::metadata::{
        ARCHIVE, COMPRESSED, ENCRYPTED, HIDDEN, NOT_INDEXED, OFFLINE, READONLY, SYSTEM, TEMPORARY,
    };

    value.bytes().try_fold(0, |flags, letter| {
        let attribute = match letter.to_ascii_uppercase() {
            b'R' => READONLY,
            b'A' => ARCHIVE,
            b'S' => SYSTEM,
            b'H' => HIDDEN,
            b'N' => NOT_INDEXED,
            b'T' => TEMPORARY,
            b'O' => OFFLINE,
            b'C' if cfg!(windows) && !writing => COMPRESSED,
            b'E' if cfg!(windows) && !writing => ENCRYPTED,
            _ => return None,
        };
        Some(flags | attribute)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hours_wrap_at_midnight() {
        let hours = Hours::parse("2200-0130").unwrap();
        for point in [2200, 2359, 0, 130] {
            assert!(hours.allows(point));
        }
        for point in [131, 1300, 2159] {
            assert!(!hours.allows(point));
        }
        for value in ["200-1300", "2460-0100", "1200-1200x", "1200-0060"] {
            assert!(Hours::parse(value).is_none());
        }
    }
}
