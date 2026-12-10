//! DIR listing with environment defaults and per-directory sorting and formatting.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::options::is_switch;
use crate::filesystem::{
    Directory, Wildcard, WildcardMode, listing_attribute_match, parent_pattern, short_name, walk,
};
use crate::io::Streams;
use crate::io::terminal::{key, page_height};
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::decode_argument_words;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let defaults = shell.env.get("DIRCMD").map(String::as_str).unwrap_or("");
    let Request { options, operands } = parse(defaults, argument_tail)?;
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

fn parse(defaults: &str, argument_tail: &str) -> io::Result<Request> {
    let mut options = Options::default();
    let mut operands = Vec::new();
    let defaults = decode_argument_words(defaults);
    let default_count = defaults.len();
    let mut default_order = String::new();
    for (index, arg) in defaults
        .into_iter()
        .chain(decode_argument_words(argument_tail))
        .enumerate()
    {
        // Track DIRCMD's ordering separately so explicit /O keys can replace it
        // instead of being appended to the inherited keys.
        if index == default_count {
            default_order = std::mem::take(&mut options.order);
        }
        let uppercase_argument = arg.to_ascii_uppercase();
        match uppercase_argument.as_str() {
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
            "/R" if cfg!(windows) => options.streams = true,
            "/-R" => options.streams = false,
            "/X" if cfg!(windows) => options.short_names = true,
            "/-X" => options.short_names = false,
            "/R" | "/X" => {
                return Err(io::Error::other(format!(
                    "DIR {arg} is unavailable on this host"
                )));
            }
            "/A" => options.attributes = Some(String::new()),
            "/-A" => options.attributes = None,
            "/O" => options.order.push_str("GN"),
            "/-O" => options.order.clear(),
            _ if uppercase_argument.starts_with("/T") && uppercase_argument.len() >= 3 => {
                let field = uppercase_argument[2..].trim_start_matches(':');
                options.time_field = match field {
                    "A" => Some('A'),
                    "C" => Some('C'),
                    "W" => Some('W'),
                    _ => return Err(io::Error::other("Invalid DIR time field")),
                };
            }
            _ if uppercase_argument.starts_with("/A") && uppercase_argument.len() >= 3 => {
                let criteria = uppercase_argument[2..].trim_start_matches(':');
                if !criteria.chars().all(|ch| "DHRASLI-".contains(ch)) {
                    return Err(io::Error::other("Unsupported DIR attribute filter"));
                }
                options.attributes = Some(criteria.into());
            }
            _ if uppercase_argument.starts_with("/O") && uppercase_argument.len() >= 3 => {
                let order = uppercase_argument[2..].trim_start_matches(':');
                if !order.chars().all(|ch| "GNESD-".contains(ch)) {
                    return Err(io::Error::other("Invalid DIR order"));
                }
                options.order.push_str(order);
            }
            _ if is_switch(&arg) => {
                if uppercase_argument.starts_with("/B") && uppercase_argument.len() > 2 {
                    return Err(io::Error::other(format!(
                        "Parameter format not correct - \"{}\".",
                        &arg[1..]
                    )));
                }
                return Err(io::Error::other(format!(
                    "Invalid switch - \"{}\".",
                    &arg[1..]
                )));
            }
            _ => operands.push(arg),
        }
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
        // Enumeration omits the dot entries. DIR synthesizes them here so they
        // participate in the same filtering and sorting as real directory entries.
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

fn render(
    shell: &Shell,
    options: &Options,
    directory: &Path,
    entries: &[Entry],
    output: &mut ListingOutput<'_>,
) -> io::Result<()> {
    if options.bare {
        for entry in entries {
            if entry.dot_directory {
                continue;
            }
            if options.recursive {
                let name = shell.paths.display_path(&entry.path);
                if options.lowercase {
                    output.line(&name.to_lowercase())?;
                } else {
                    output.line(&name)?;
                }
            } else {
                output.line(entry.display_name(options.lowercase))?;
            }
        }
    } else {
        print_heading(shell, directory, output)?;
        if let Some(column_major) = options.wide {
            render_wide(options, entries, column_major, output)?;
        } else {
            for entry in entries {
                let name = entry.display_name(options.lowercase);
                let path = &entry.path;
                let info = &entry.metadata;
                let timestamp = entry_timestamp(info, options.time_field)
                    .map(|value| {
                        let local: chrono::DateTime<chrono::Local> = value.into();
                        local.format("%m/%d/%Y  %I:%M %p").to_string()
                    })
                    .unwrap_or_default();
                let size = if info.is_dir() {
                    "<DIR>".into()
                } else {
                    format_number(info.len(), options.plain_numbers)
                };
                let owner = if options.owner {
                    format!("{:<20} ", crate::platform::metadata::owner_name(path, info))
                } else {
                    String::new()
                };
                let short = if options.short_names {
                    let alias = if entry.dot_directory {
                        String::new()
                    } else {
                        short_name(path, name)
                    };
                    format!("{alias:<12} ")
                } else {
                    String::new()
                };
                let line = if options.old_layout {
                    format!("{name:<14} {size:>14} {timestamp} {owner}")
                } else if info.is_dir() {
                    format!("{timestamp}    {size:<14} {short}{owner}{name}")
                } else {
                    format!("{timestamp}    {size:>14} {short}{owner}{name}")
                };
                output.line(&line)?;
                #[cfg(windows)]
                if options.streams {
                    for (stream, size) in crate::platform::metadata::alternate_streams(path)? {
                        let size = format_number(size, options.plain_numbers);
                        output.line(&format!("{size:>38} {name}{stream}"))?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn render_wide(
    options: &Options,
    entries: &[Entry],
    column_major: bool,
    output: &mut ListingOutput<'_>,
) -> io::Result<()> {
    // Brackets consume two of the three spaces reserved after the filename.
    let width = entries
        .iter()
        .map(|entry| entry.display_name(options.lowercase).chars().count())
        .max()
        .unwrap_or(1)
        + 3;
    let columns = (80 / width).max(1);
    let rows = if column_major {
        entries.len() / columns + 1
    } else {
        entries.len().div_ceil(columns)
    };
    let mut line = String::new();
    for row in 0..rows {
        line.clear();
        for column in 0..columns {
            let index = if column_major {
                column * rows + row
            } else {
                row * columns + column
            };
            if let Some(entry) = entries.get(index) {
                let name = entry.display_name(options.lowercase);
                let directory = entry.metadata.is_dir();
                if directory {
                    line.push('[');
                }
                line.push_str(name);
                if directory {
                    line.push(']');
                }
                if column + 1 < columns {
                    let name_width = name.chars().count() + if directory { 2 } else { 0 };
                    line.extend(std::iter::repeat_n(' ', width.saturating_sub(name_width)));
                }
            }
        }
        output.line(&line)?;
    }
    Ok(())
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
