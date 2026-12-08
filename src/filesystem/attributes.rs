//! DOS attribute filtering and short filenames.

use std::{fs, path::Path};

pub(crate) fn attribute_match(
    unix_hidden_name: Option<&Path>,
    metadata: &fs::Metadata,
    criteria: Option<&str>,
) -> bool {
    #[cfg(windows)]
    let attr = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes()
    };
    #[cfg(not(windows))]
    let attr = u32::from(metadata.permissions().readonly())
        | if unix_hidden_name
            .and_then(Path::file_name)
            .is_some_and(|name| name.to_string_lossy().starts_with('.'))
        {
            2
        } else {
            0
        };
    #[cfg(windows)]
    let _ = unix_hidden_name;
    let Some(criteria) = criteria else {
        return attr & 6 == 0;
    };
    let mut negative = false;
    for ch in criteria.chars() {
        let matches = match ch {
            '-' => {
                negative = true;
                continue;
            }
            'D' => metadata.is_dir(),
            'R' => attr & 1 != 0,
            'H' => attr & 2 != 0,
            'S' => attr & 4 != 0,
            'A' => attr & 32 != 0,
            'L' => metadata.is_symlink(),
            'I' => attr & 8192 != 0,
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
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_OFFLINE;
        path.metadata()
            .is_ok_and(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_OFFLINE != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}
pub(crate) fn is_hidden(path: &Path, metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = path;
        metadata.file_attributes() & 6 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = metadata;
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with('.'))
    }
}
/// Format the fixed-width attribute field used by the percent-tilde-a modifier.
pub(crate) fn modifier_attributes(path: &Path, metadata: &fs::Metadata) -> String {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_ATTRIBUTE_TEMPORARY,
        };

        let _ = path;
        let attrs = metadata.file_attributes();
        [
            (FILE_ATTRIBUTE_DIRECTORY, 'd'),
            (FILE_ATTRIBUTE_READONLY, 'r'),
            (FILE_ATTRIBUTE_ARCHIVE, 'a'),
            (FILE_ATTRIBUTE_HIDDEN, 'h'),
            (FILE_ATTRIBUTE_SYSTEM, 's'),
            (FILE_ATTRIBUTE_COMPRESSED, 'c'),
            (FILE_ATTRIBUTE_OFFLINE, 'o'),
            (FILE_ATTRIBUTE_TEMPORARY, 't'),
            (FILE_ATTRIBUTE_REPARSE_POINT, 'l'),
        ]
        .into_iter()
        .map(|(flag, letter)| if attrs & flag != 0 { letter } else { '-' })
        .chain(['-', '-'])
        .collect()
    }
    #[cfg(not(windows))]
    {
        let mut attrs = ['-'; 11];
        if metadata.is_dir() {
            attrs[0] = 'd';
        }
        if metadata.permissions().readonly() {
            attrs[1] = 'r';
        }
        if is_hidden(path, metadata) {
            attrs[3] = 'h';
        }
        if metadata.is_symlink() {
            attrs[8] = 'l';
        }
        attrs.into_iter().collect()
    }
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
