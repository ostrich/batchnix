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
