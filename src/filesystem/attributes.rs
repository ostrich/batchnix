//! DOS attribute filtering and short filenames.

use std::{fs, path::Path};

use crate::platform::metadata::{
    ARCHIVE, COMPRESSED, DIRECTORY, HIDDEN, NO_SCRUB, NOT_INDEXED, OFFLINE, READONLY, REPARSE,
    SYSTEM, TEMPORARY, dos_attributes, file_attributes,
};

/// DIR treats leading dots as ordinary names until ATTRIB marks them hidden.
pub(crate) fn listing_attribute_match(
    path: &Path,
    metadata: &fs::Metadata,
    criteria: Option<&str>,
) -> bool {
    attribute_match(file_attributes(path, metadata, false), criteria)
}

pub(crate) fn attribute_match(flags: u32, criteria: Option<&str>) -> bool {
    let Some(criteria) = criteria else {
        return flags & (HIDDEN | SYSTEM) == 0;
    };
    let mut negative = false;
    for ch in criteria.chars() {
        let matches = match ch {
            '-' => {
                negative = true;
                continue;
            }
            'D' => flags & DIRECTORY != 0,
            'R' => flags & READONLY != 0,
            'H' => flags & HIDDEN != 0,
            'S' => flags & SYSTEM != 0,
            'A' => flags & ARCHIVE != 0,
            'L' => flags & REPARSE != 0,
            'I' => flags & NOT_INDEXED != 0,
            'O' => flags & OFFLINE != 0,
            'X' => flags & NO_SCRUB != 0,
            _ => false,
        };
        if matches == negative {
            return false;
        }
        negative = false;
    }
    true
}

pub(crate) fn is_offline(path: &Path) -> bool {
    #[cfg(unix)]
    if path.is_symlink() {
        return path.canonicalize().is_ok_and(|target| is_offline(&target));
    }
    path.metadata()
        .is_ok_and(|metadata| dos_attributes(path, &metadata) & OFFLINE != 0)
}

pub(crate) fn is_hidden(path: &Path, metadata: &fs::Metadata) -> bool {
    dos_attributes(path, metadata) & (HIDDEN | SYSTEM) != 0
}

/// Build the attribute string for `%~a1`. Each flag has a fixed position,
/// so missing flags appear as dashes.
pub(crate) fn modifier_attributes(path: &Path, metadata: &fs::Metadata) -> String {
    let attrs = dos_attributes(path, metadata);
    [
        (DIRECTORY, 'd'),
        (READONLY, 'r'),
        (ARCHIVE, 'a'),
        (HIDDEN, 'h'),
        (SYSTEM, 's'),
        (COMPRESSED, 'c'),
        (OFFLINE, 'o'),
        (TEMPORARY, 't'),
        (REPARSE, 'l'),
    ]
    .into_iter()
    .map(|(flag, letter)| if attrs & flag != 0 { letter } else { '-' })
    .chain(['-', '-'])
    .collect()
}

pub(crate) fn short_name(path: &Path, name: &str) -> String {
    #[cfg(windows)]
    {
        crate::platform::metadata::short_name(path)
            .filter(|short| !short.eq_ignore_ascii_case(name))
            .unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        let _ = (path, name);
        String::new()
    }
}
