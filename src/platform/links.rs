//! Link creation through the filesystem operations available on the host.

use std::{fs, io, path::Path};

pub(crate) fn symbolic(link: &Path, target: &Path, directory: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        let _ = directory;
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    if directory {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

pub(crate) fn hard(link: &Path, target: &Path) -> io::Result<()> {
    // A file symlink can itself be hard-linked, including a dangling one.
    let entry = target.symlink_metadata()?;
    if super::metadata::is_directory_entry(&entry)
        || (cfg!(unix) && entry.is_symlink() && target.is_dir())
    {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    fs::hard_link(target, link)
}

pub(crate) fn junction(link: &Path, target: &Path) -> io::Result<()> {
    let target = std::path::absolute(target)?;
    #[cfg(unix)]
    return symbolic(link, &target, true);
    #[cfg(windows)]
    super::windows_fs::create_junction(link, &target)
}

pub(crate) fn remove_directory_link(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return fs::remove_file(path);
    #[cfg(windows)]
    fs::remove_dir(path)
}
