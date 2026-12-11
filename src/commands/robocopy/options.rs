//! ROBOCOPY command-line options and selection operands.

use chrono::{Days, Local, NaiveDate};

use crate::filesystem::{ShellPaths, Wildcard, WildcardMode};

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
    pub(super) security: bool,
}

impl Metadata {
    fn parse(flags: &str) -> Option<Self> {
        flags
            .chars()
            .all(|flag| "DATX".contains(flag) || cfg!(windows) && flag == 'S')
            .then(|| Self {
                data: flags.contains('D'),
                attributes: flags.contains('A'),
                times: flags.contains('T'),
                skip_streams: flags.contains('X'),
                security: flags.contains('S'),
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
    pub(super) masks: Vec<Mask>,
    pub(super) exclude_files: Vec<Mask>,
    pub(super) exclude_dirs: Vec<Mask>,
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
    pub(super) min_age: Option<NaiveDate>,
    pub(super) max_age: Option<NaiveDate>,
    pub(super) min_access: Option<NaiveDate>,
    pub(super) max_access: Option<NaiveDate>,
    pub(super) retries: u64,
    pub(super) wait: u64,
    pub(super) flags: Vec<String>,
    pub(super) log: Option<Log>,
    pub(super) save: Option<String>,
    pub(super) job_options: Vec<String>,
    pub(super) threads: Option<usize>,
    #[cfg(windows)]
    pub(super) include_attributes: u32,
    #[cfg(windows)]
    pub(super) exclude_attributes: u32,
    #[cfg(windows)]
    pub(super) add_attributes: u32,
    #[cfg(windows)]
    pub(super) remove_attributes: u32,
    #[cfg(windows)]
    pub(super) reset_archive: bool,
}

pub(super) struct Mask {
    pub(super) text: String,
    wildcard: Wildcard,
    path: bool,
}

impl Mask {
    fn new(text: String) -> Self {
        let normalized = text.replace('\\', "/");
        Self {
            wildcard: Wildcard::new(&normalized, WildcardMode::Dos),
            path: normalized.contains(['/', ':']),
            text,
        }
    }

    pub(super) fn matches(&self, name: &str, relative: &str, absolute: &str) -> bool {
        if self.path {
            self.wildcard.matches(relative) || self.wildcard.matches(absolute)
        } else {
            self.wildcard.matches(name)
        }
    }
}

impl Request {
    pub(super) fn resolve_masks(&mut self, paths: &ShellPaths) -> std::io::Result<()> {
        // Keep the original spelling for reports and job files. The planner
        // compares paths in host coordinates, including wildcard components.
        for mask in self
            .masks
            .iter_mut()
            .chain(&mut self.exclude_files)
            .chain(&mut self.exclude_dirs)
        {
            if ShellPaths::drive_prefix(&mask.text).is_some() || mask.text.starts_with('\\') {
                let path = paths.resolve_path(&mask.text)?;
                mask.wildcard = Wildcard::new(
                    &path.to_string_lossy().replace('\\', "/"),
                    WildcardMode::Dos,
                );
            }
        }
        Ok(())
    }

    pub(super) fn flag(&self, value: &str) -> bool {
        self.flags.iter().any(|flag| flag == value)
    }

    pub(super) fn parse(layers: Vec<Vec<String>>) -> Result<Self, String> {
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
            threads: None,
            #[cfg(windows)]
            include_attributes: 0,
            #[cfg(windows)]
            exclude_attributes: 0,
            #[cfg(windows)]
            add_attributes: 0,
            #[cfg(windows)]
            remove_attributes: 0,
            #[cfg(windows)]
            reset_archive: false,
        };
        for arguments in layers {
            request.parse_layer(arguments)?;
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
            request.masks.push(Mask::new("*.*".into()));
        }
        Ok(request)
    }

    fn parse_layer(&mut self, arguments: Vec<String>) -> Result<(), String> {
        let request = self;
        let mut args = arguments.into_iter().peekable();
        // Each job or command-line layer can supply its own source and destination.
        // Operands that follow those roots accumulate as file masks.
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
                    request.masks.push(Mask::new(arg));
                }
                continue;
            }
            let (name, value) = arg.split_once(':').unwrap_or((&arg, ""));
            let upper = name.to_ascii_uppercase();
            let invalid = || format!("Invalid Parameter: \"{arg}\"");
            if arg.contains(':')
                && !matches!(
                    upper.as_str(),
                    "/SD"
                        | "/DD"
                        | "/SAVE"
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
                let today = Local::now().date_naive();
                let days = number()?;
                if days < 1900 {
                    today.checked_sub_days(Days::new(days)).ok_or_else(invalid)
                } else {
                    NaiveDate::parse_from_str(value, "%Y%m%d").map_err(|_| invalid())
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
                #[cfg(windows)]
                "/A" | "/M" if value.is_empty() => {
                    request.include_attributes = parse_attributes("A", false).unwrap();
                    request.reset_archive = upper == "/M";
                }
                #[cfg(windows)]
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
                        target.push(Mask::new(args.next().unwrap()));
                    }
                }
                "/LOG" | "/LOG+" | "/UNILOG" | "/UNILOG+" if !value.is_empty() => {
                    request.log = Some(Log {
                        path: value.into(),
                        append: upper.ends_with('+'),
                        unicode: upper.starts_with("/UNI"),
                    });
                }
                "/L" | "/CREATE" | "/TIMFIX" | "/XC" | "/XN" | "/XO" | "/XX" | "/XL" | "/IS"
                | "/IT" | "/FFT" | "/DST" | "/XJ" | "/XJD" | "/XJF" | "/SL" | "/X" | "/V"
                | "/TS" | "/FP" | "/BYTES" | "/NS" | "/NC" | "/NFL" | "/NDL" | "/NP" | "/NJH"
                | "/NJS" | "/TEE" | "/UNICODE" | "/QUIT"
                    if !arg.contains(':') =>
                {
                    request.flags.push(upper);
                }
                _ => return Err(unsupported(&arg)),
            }
        }
        Ok(())
    }
}

fn unsupported(arg: &str) -> String {
    format!("Unsupported parameter: \"{arg}\"")
}

fn switch(arg: &str) -> bool {
    arg.starts_with('/') && (cfg!(windows) || !arg[1..].split(':').next().unwrap().contains('/'))
}

#[cfg(windows)]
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
            b'C' if !writing => COMPRESSED,
            b'E' if !writing => ENCRYPTED,
            _ => return None,
        };
        Some(flags | attribute)
    })
}
