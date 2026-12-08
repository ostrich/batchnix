//! Host file identity, ownership, and attributes.

use std::{fs, io, path::Path};

#[cfg(windows)]
pub(crate) use super::windows_fs::{
    archived, clear_archive, short_name, streams as alternate_streams, volume,
};

pub(crate) fn owner_name(path: &Path, metadata: &fs::Metadata) -> String {
    #[cfg(windows)]
    {
        let _ = metadata;
        super::windows_fs::owner(path).unwrap_or_else(|| "...".into())
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        let uid = metadata.uid().to_string();
        std::process::Command::new("id")
            .args(["-nu", &uid])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().into())
            .unwrap_or(uid)
    }
}

pub(crate) fn same_file(left: &Path, right: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let left = left.metadata()?;
        let right = right.metadata()?;
        Ok((left.dev(), left.ino()) == (right.dev(), right.ino()))
    }
    #[cfg(windows)]
    {
        super::windows_fs::same_file(left, right)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileIdentity(u64, u64);

impl FileIdentity {
    pub(crate) fn at(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        return Ok(Self::from_metadata(&path.symlink_metadata()?));
        #[cfg(windows)]
        Self::from_windows(super::windows_fs::entry_identity(path)?)
    }

    pub(crate) fn from_file(file: &fs::File) -> io::Result<Self> {
        #[cfg(unix)]
        return Ok(Self::from_metadata(&file.metadata()?));
        #[cfg(windows)]
        Self::from_windows(super::windows_fs::handle_identity(file)?)
    }

    #[cfg(unix)]
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self(metadata.dev(), metadata.ino())
    }

    #[cfg(windows)]
    fn from_windows((volume, index): (u32, u64)) -> io::Result<Self> {
        if index == 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "File identity is unavailable",
            ));
        }
        Ok(Self(u64::from(volume), index))
    }
}

pub(crate) fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(unix)]
    metadata.is_symlink()
}

pub(crate) fn is_directory_entry(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
        metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0
    }
    #[cfg(unix)]
    metadata.is_dir()
}

pub(crate) fn copy_times(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    let times = fs::FileTimes::new()
        .set_modified(metadata.modified()?)
        .set_accessed(metadata.accessed()?);
    let mut open = fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
        };
        open.access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        open.open(path)?
            .set_times(times.set_created(metadata.created()?))
    }
    #[cfg(unix)]
    open.read(true).open(path)?.set_times(times)
}

#[cfg(windows)]
pub(crate) fn set_copy_attributes(
    path: &Path,
    metadata: &fs::Metadata,
    add: u32,
    remove: u32,
) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    const SETTABLE: u32 = FILE_ATTRIBUTE_ARCHIVE
        | FILE_ATTRIBUTE_HIDDEN
        | FILE_ATTRIBUTE_SYSTEM
        | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED
        | FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_READONLY
        | FILE_ATTRIBUTE_TEMPORARY;
    super::windows_fs::set_attributes(
        path,
        ((metadata.file_attributes() | add) & !remove) & SETTABLE,
    )
}
