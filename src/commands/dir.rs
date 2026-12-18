//! DIR listing with environment defaults and per-directory sorting and formatting.

mod render;

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::compact::{self, Argument};
use crate::filesystem::{
    Directory, Wildcard, WildcardMode, listing_attribute_match, parent_pattern, walk,
};
use crate::io::Streams;
use crate::io::terminal::{key, page_height};
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::ArgumentTail;
use render::render;

pub(super) fn run(
    shell: &mut Shell,
    tail: ArgumentTail<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    let defaults = shell.env.get("DIRCMD").map(String::as_str).unwrap_or("");
    let Request { options, operands } = parse(defaults, tail)?;
    if list(shell, streams, &options, operands)? {
        shell.complete_with_status(0)
    } else {
        streams.write_stderr_line("File Not Found")?;
        shell.complete_with_status(1)
    }
}

struct Request {
    options: Options,
    operands: Vec<String>,
}

#[derive(Default)]
struct Options {
    bare: bool,
    recursive: bool,
    attributes: Option<String>,
    order: String,
    lowercase: bool,
    time_field: Option<char>,
    wide: Option<bool>,
    old_layout: bool,
    plain_numbers: bool,
    paged: bool,
    owner: bool,
    streams: bool,
    short_names: bool,
}

fn parse(defaults: &str, arguments: ArgumentTail<'_>) -> io::Result<Request> {
    let mut options = Options::default();
    let mut operands = Vec::new();
    let defaults = compact::scan(ArgumentTail::new(defaults)).collect::<Vec<_>>();
    let default_count = defaults.len();
    let mut default_order = String::new();
    let mut short_switch = None;
    for (index, arg) in defaults
        .into_iter()
        .chain(compact::scan(arguments))
        .enumerate()
    {
        // Keep the order from DIRCMD separate so a command-line /O can
        // replace it without inheriting extra sort keys.
        if index == default_count {
            default_order = std::mem::take(&mut options.order);
        }
        if let Argument::Operand(_) = arg {
            operands.push(arg.decode());
            continue;
        }
        let arg = arg.decode();
        let uppercase_argument = arg.to_ascii_uppercase();
        // DIR distinguishes an unknown switch (/ZZ) from an unexpected
        // value on a known one (/XYZ). Only A, O and T accept values.
        let width = if uppercase_argument.starts_with("/-") {
            3
        } else {
            2
        };
        let (key, value) = uppercase_argument
            .split_at_checked(width)
            .unwrap_or((&uppercase_argument, ""));
        let invalid_value = || {
            io::Error::other(format!(
                "Parameter format not correct - \"{}\".",
                arg[2..].trim_start_matches(':')
            ))
        };
        match key {
            "/T" if !value.is_empty() => {
                let field = value.trim_start_matches(':');
                options.time_field = match field {
                    "A" => Some('A'),
                    "C" => Some('C'),
                    "W" => Some('W'),
                    _ => return Err(invalid_value()),
                };
                continue;
            }
            "/A" if !value.is_empty() => {
                options.attributes = Some(super::options::attribute_letters(&arg[2..])?);
                continue;
            }
            "/O" if !value.is_empty() => {
                let order = super::options::switch_letters(&arg[2..], "GNESD-")?;
                options.order.push_str(&order);
                continue;
            }
            "/B" => options.bare = true,
            "/-B" => options.bare = false,
            "/S" => options.recursive = true,
            "/-S" => options.recursive = false,
            "/L" => options.lowercase = true,
            "/-L" => options.lowercase = false,
            "/T" | "/-T" => options.time_field = None,
            "/W" => options.wide = Some(false),
            "/D" => options.wide = Some(true),
            "/-W" | "/-D" => options.wide = None,
            "/N" => options.old_layout = false,
            "/-N" => options.old_layout = true,
            "/C" => options.plain_numbers = false,
            "/-C" => options.plain_numbers = true,
            "/P" => options.paged = true,
            "/-P" => options.paged = false,
            "/4" => {}
            "/Q" => options.owner = true,
            "/-Q" => options.owner = false,
            "/R" => options.streams = true,
            "/-R" => options.streams = false,
            "/X" => short_switch = Some(arg.clone()),
            "/-X" => short_switch = None,
            "/A" => options.attributes = Some(String::new()),
            "/-A" => options.attributes = None,
            "/O" => options.order.push_str("GN"),
            "/-O" => options.order.clear(),
            _ => {
                return Err(io::Error::other(format!(
                    "Invalid switch - \"{}\".",
                    &arg[1..]
                )));
            }
        }
        if !value.is_empty() {
            return Err(super::options::invalid_parameter(&arg[1..]));
        }
        if !cfg!(windows) && options.streams {
            return Err(io::Error::other(format!(
                "DIR {arg} is unavailable on this host"
            )));
        }
    }
    // A bare listing never requests a short-name column. /B can
    // follow /X, and later syntax errors take precedence over layout.
    if let Some(arg) = short_switch
        && !options.bare
    {
        if !cfg!(windows) {
            return Err(io::Error::other(format!(
                "DIR {arg} is unavailable on this host"
            )));
        }
        options.short_names = true;
    }
    // An explicit ascending name order leaves the environment's order in use.
    if !default_order.is_empty() && (options.order.is_empty() || options.order == "N") {
        options.order = default_order;
    } else if default_order.starts_with('-') && !options.order.starts_with('-') {
        options.order.insert(0, '-');
    }
    if operands.is_empty() {
        operands.push(".".into());
    }
    Ok(Request { options, operands })
}

fn list(
    shell: &Shell,
    streams: &mut Streams,
    options: &Options,
    operands: Vec<String>,
) -> io::Result<bool> {
    let mut found = false;
    let page_height =
        if options.paged && streams.stdin().is_terminal() && streams.stdout().is_terminal() {
            page_height(23)
        } else {
            usize::MAX
        };
    let mut output = ListingOutput {
        streams,
        printed_lines: 0,
        owners: Default::default(),
        page_height,
    };
    #[cfg(windows)]
    let mut previous_volume = None;
    for arg in operands {
        let path = shell.paths.resolve_path(&arg)?;
        let is_directory = path.is_dir();
        let (directory, pattern) = if is_directory {
            (path, "*")
        } else {
            let (parent, pattern) = parent_pattern(&arg);
            (shell.paths.resolve_path(parent)?, pattern)
        };
        let mask = Wildcard::new(pattern, WildcardMode::Dos);
        let free_bytes = {
            #[cfg(windows)]
            {
                if !options.bare
                    && let Some(volume) = crate::platform::metadata::volume(&directory)
                {
                    let identity = (volume.drive, volume.serial);
                    if previous_volume != Some(identity) {
                        let drive = volume.drive;
                        if volume.label.is_empty() {
                            output.line(&format!(" Volume in drive {drive} has no label."))?;
                        } else {
                            output
                                .line(&format!(" Volume in drive {drive} is {}", volume.label))?;
                        }
                        output.line(&format!(
                            " Volume Serial Number is {:04X}-{:04X}",
                            volume.serial >> 16,
                            volume.serial & 0xffff
                        ))?;
                        previous_volume = Some(identity);
                    }
                    volume.free_bytes
                } else {
                    None
                }
            }
            #[cfg(not(windows))]
            None
        };
        // The recursive footer totals only displayed entries, while each directory
        // still prints its own file count. See dir-torture.display.results-recursive-totals.
        let mut totals = ListingTotals::default();
        let mut print = |directory: &Path, listing: &Directory| -> io::Result<()> {
            let entries = sorted_entries(directory, listing, &mask, options)?;
            if entries.is_empty() {
                if !options.bare && !options.recursive && directory.is_dir() {
                    print_heading(shell, directory, &mut output)?;
                }
                return Ok(());
            }
            found = true;
            render(shell, options, directory, &entries, &mut output)?;
            if !options.bare {
                let local = ListingTotals::from_entries(&entries);
                local.print_files(options, &mut output)?;
                if options.recursive {
                    totals.add(&local);
                } else {
                    local.print_directories(options, free_bytes, &mut output)?;
                }
            }
            Ok(())
        };
        if options.recursive && directory.is_dir() {
            walk(&directory, &mut print)?;
        } else {
            print(&directory, &Directory::new(&directory))?;
        }
        if options.recursive && !options.bare && (totals.files != 0 || totals.directories != 0) {
            output.line("\n     Total Files Listed:")?;
            totals.print_files(options, &mut output)?;
            totals.print_directories(options, free_bytes, &mut output)?;
        }
    }
    Ok(found)
}

struct Entry {
    path: PathBuf,
    metadata: fs::Metadata,
    name: String,
    folded: String,
    dot_directory: bool,
}

impl Entry {
    fn new(path: PathBuf, metadata: fs::Metadata, name: String, dot_directory: bool) -> Self {
        let folded = name.to_lowercase();
        Self {
            path,
            metadata,
            name,
            folded,
            dot_directory,
        }
    }

    fn size(&self) -> u64 {
        if self.metadata.is_dir() {
            0
        } else {
            self.metadata.len()
        }
    }

    fn extension(&self) -> &str {
        if self.dot_directory {
            return "";
        }
        self.folded.rsplit_once('.').map_or("", |(_, ext)| ext)
    }

    fn display_name(&self, lowercase: bool) -> &str {
        if lowercase { &self.folded } else { &self.name }
    }
}

fn sorted_entries(
    directory: &Path,
    listing: &Directory,
    mask: &Wildcard,
    options: &Options,
) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    if let Some(parent) = directory.parent()
        && directory.is_dir()
    {
        // The directory listing leaves out `.` and `..`. Add them back
        // before filtering and sorting so DIR treats them like other entries.
        for (name, path) in [(".", directory), ("..", parent)] {
            if mask.matches(name) {
                let metadata = path.metadata()?;
                if listing_attribute_match(path, &metadata, options.attributes.as_deref()) {
                    entries.push(Entry::new(path.to_owned(), metadata, name.to_owned(), true));
                }
            }
        }
    }
    for path in listing.matches(mask)? {
        let metadata = path.symlink_metadata()?;
        if listing_attribute_match(&path, &metadata, options.attributes.as_deref()) {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            entries.push(Entry::new(path, metadata, name, false));
        }
    }
    entries.sort_by(|left, right| {
        let mut reversed = false;
        for key in options.order.chars() {
            if key == '-' {
                reversed = true;
                continue;
            }
            let order = match key {
                'G' => right.metadata.is_dir().cmp(&left.metadata.is_dir()),
                'S' => left.size().cmp(&right.size()),
                'E' => left.extension().cmp(right.extension()),
                'D' => entry_timestamp(&left.metadata, options.time_field)
                    .cmp(&entry_timestamp(&right.metadata, options.time_field)),
                _ => left.folded.cmp(&right.folded),
            };
            if !order.is_eq() {
                return if reversed { order.reverse() } else { order };
            }
            reversed = false;
        }
        std::cmp::Ordering::Equal
    });
    Ok(entries)
}

fn print_heading(
    shell: &Shell,
    directory: &Path,
    output: &mut ListingOutput<'_>,
) -> io::Result<()> {
    let display: PathBuf = directory.components().collect();
    output.line(&format!(
        "\n Directory of {}\n",
        shell.paths.display_path(&display)
    ))
}

#[derive(Default)]
struct ListingTotals {
    files: usize,
    bytes: u64,
    directories: usize,
}

impl ListingTotals {
    fn from_entries(entries: &[Entry]) -> Self {
        let mut totals = Self::default();
        for entry in entries {
            if entry.metadata.is_dir() {
                totals.directories += 1;
            } else {
                totals.files += 1;
                totals.bytes += entry.size();
            }
        }
        totals
    }

    fn add(&mut self, other: &Self) {
        self.files += other.files;
        self.bytes += other.bytes;
        self.directories += other.directories;
    }

    fn print_files(&self, options: &Options, output: &mut ListingOutput<'_>) -> io::Result<()> {
        output.line(&format!(
            "{:>16} File(s) {:>14} bytes",
            self.files,
            format_number(self.bytes, options.plain_numbers)
        ))
    }

    fn print_directories(
        &self,
        options: &Options,
        free_bytes: Option<u64>,
        output: &mut ListingOutput<'_>,
    ) -> io::Result<()> {
        let mut line = format!("{:>16} Dir(s)", self.directories);
        if let Some(bytes) = free_bytes {
            line.push_str(&format!(
                "  {:>14} bytes free",
                format_number(bytes, options.plain_numbers)
            ));
        }
        output.line(&line)
    }
}

struct ListingOutput<'a> {
    streams: &'a mut Streams,
    printed_lines: usize,
    owners: crate::platform::metadata::Owners,
    page_height: usize,
}

impl ListingOutput<'_> {
    fn line(&mut self, text: &str) -> io::Result<()> {
        if self.printed_lines >= self.page_height {
            self.streams
                .write_stdout_text("Press any key to continue . . . ")?;
            self.streams.stdout_mut().flush()?;
            key(self.streams, None)?;
            self.streams.write_stdout_line("")?;
            self.printed_lines = 0;
        }
        self.streams.write_stdout_line(text)?;
        self.printed_lines = self
            .printed_lines
            .saturating_add(1 + text.matches('\n').count());
        Ok(())
    }
}

fn format_number(number: u64, plain: bool) -> String {
    let digits = number.to_string();
    if plain {
        return digits;
    }
    let mut output = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            output.push(',');
        }
        output.push(digit);
    }
    output
}

fn entry_timestamp(metadata: &fs::Metadata, field: Option<char>) -> Option<std::time::SystemTime> {
    match field {
        Some('A') => metadata.accessed().ok(),
        Some('C') => metadata.created().ok(),
        _ => metadata.modified().ok(),
    }
}
