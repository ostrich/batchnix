//! DIR row formatting and wide-column layout.

use std::{io, path::Path};

use super::{Entry, ListingOutput, Options, entry_timestamp, format_number, print_heading};
use crate::filesystem::short_name;
use crate::io::terminal::output_width;
use crate::shell::Shell;

pub(super) fn render(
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
                    format!("{:<20} ", output.owners.name(path, info))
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
    // CMD lays out redirected listings as if the console were 80 columns wide.
    let available = output_width(output.streams.stdout()).unwrap_or(80);
    let columns = (available / width).max(1);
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
