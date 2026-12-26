//! Native file transfer and permission operations.

mod directory;
mod restart;
mod staged;
pub(crate) use restart::{checkpoint_name, copy_restartable};
pub(crate) use staged::{StagedFile, replace_blocking_file};

use std::{fs, io, path::Path};

#[cfg(windows)]
pub(crate) use super::windows_fs::{copy_security, decrypt};

#[cfg(windows)]
pub(crate) fn sharing_violation(error: &io::Error) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};
    error
        .raw_os_error()
        .is_some_and(|code| matches!(code as u32, ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION))
}

#[cfg(unix)]
pub(crate) fn sharing_violation(_: &io::Error) -> bool {
    false
}

pub(crate) struct CopyOptions {
    #[cfg(windows)]
    pub(crate) allow_decrypted: bool,
    #[cfg(windows)]
    pub(crate) unbuffered: bool,
    pub(crate) sparse: bool,
    pub(crate) dense: bool,
    pub(crate) no_clone: bool,
    #[cfg(windows)]
    pub(crate) compress: bool,
    #[cfg(windows)]
    pub(crate) restartable: bool,
}

pub(crate) fn copy_with_options(
    file: &Path,
    destination: &Path,
    options: CopyOptions,
) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            COPY_FILE_ALLOW_DECRYPTED_DESTINATION, COPY_FILE_ENABLE_SPARSE_COPY,
            COPY_FILE_NO_BUFFERING, COPY_FILE_NO_OFFLOAD, COPY_FILE_REQUEST_COMPRESSED_TRAFFIC,
            COPY_FILE_RESTARTABLE,
        };
        let mut flags = 0;
        for (requested, flag) in [
            (
                options.allow_decrypted,
                COPY_FILE_ALLOW_DECRYPTED_DESTINATION,
            ),
            (options.unbuffered, COPY_FILE_NO_BUFFERING),
            (
                options.sparse && !options.dense,
                COPY_FILE_ENABLE_SPARSE_COPY,
            ),
            (options.no_clone, COPY_FILE_NO_OFFLOAD),
            (options.compress, COPY_FILE_REQUEST_COMPRESSED_TRAFFIC),
            (options.restartable, COPY_FILE_RESTARTABLE),
        ] {
            if requested {
                flags |= flag;
            }
        }
        crate::platform::windows_fs::copy(file, destination, flags)?;
    }
    #[cfg(unix)]
    {
        #[cfg(target_os = "macos")]
        let dense_by_default = {
            use std::os::unix::fs::MetadataExt;
            let metadata = file.metadata()?;
            metadata.blocks().saturating_mul(512) < metadata.len()
        };
        #[cfg(not(target_os = "macos"))]
        let dense_by_default = false;
        if options.sparse || options.dense || options.no_clone || dense_by_default {
            copy_posix(file, destination, options.sparse && !options.dense)?;
        } else {
            fs::copy(file, destination)?;
        }
    }
    Ok(())
}

pub(crate) fn copy_binary(source: &Path, destination: &Path, _restartable: bool) -> io::Result<()> {
    #[cfg(windows)]
    if _restartable {
        use windows_sys::Win32::Storage::FileSystem::COPY_FILE_RESTARTABLE;
        return super::windows_fs::copy(source, destination, COPY_FILE_RESTARTABLE);
    }
    fs::copy(source, destination).map(|_| ())
}

#[cfg(unix)]
fn copy_posix(source: &Path, destination: &Path, sparse: bool) -> io::Result<()> {
    use std::io::{Read, Seek, Write};
    use std::os::unix::fs::MetadataExt;

    let mut input = fs::File::open(source)?;
    let metadata = input.metadata()?;
    let sparse = sparse && metadata.blocks().saturating_mul(512) < metadata.len();
    let mut output = fs::File::create(destination)?;
    #[cfg(target_os = "macos")]
    let mut holes = Vec::new();
    let mut hole = 0u64;
    let mut block = [0; 64 * 1024];
    loop {
        let read = input.read(&mut block)?;
        let data = &block[..read];
        if read != 0 && sparse && data.iter().all(|&byte| byte == 0) {
            hole += read as u64;
            continue;
        }
        if hole != 0 {
            let end = output.seek(std::io::SeekFrom::Current(hole as i64))?;
            #[cfg(target_os = "macos")]
            holes.push((end - hole, end));
            #[cfg(not(target_os = "macos"))]
            let _ = end;
            hole = 0;
        }
        if read == 0 {
            break;
        }
        output.write_all(data)?;
    }
    let length = output.stream_position()?;
    output.set_len(length)?;
    #[cfg(target_os = "macos")]
    if !holes.is_empty() {
        let block = output.metadata()?.blksize().max(1);
        // APFS can allocate space in a gap when we extend the file.
        // Wait until the file reaches its final size, then release the
        // blocks for consecutive stretches of zeros in one operation each.
        for (start, end) in holes {
            punch_macos_blocks(&output, start, end, block)?;
        }
    }
    output.set_permissions(metadata.permissions())
}

#[cfg(target_os = "macos")]
fn punch_macos_blocks(output: &fs::File, start: u64, end: u64, block: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let offset = start.next_multiple_of(block);
    let length = (end / block * block).saturating_sub(offset);
    if length != 0 {
        let hole = libc::fpunchhole_t {
            fp_flags: 0,
            reserved: 0,
            fp_offset: offset as libc::off_t,
            fp_length: length as libc::off_t,
        };
        // SAFETY: output owns the live fd and F_PUNCHHOLE reads the initialized hole.
        if unsafe { libc::fcntl(output.as_raw_fd(), libc::F_PUNCHHOLE, &hole) } == -1 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Unsupported {
                return Err(error);
            }
        }
    }
    Ok(())
}

pub(crate) fn clear_readonly(path: &Path) -> io::Result<()> {
    let mut permissions = path.metadata()?.permissions();
    #[cfg(windows)]
    #[allow(
        clippy::permissions_set_readonly_false,
        reason = "Windows clears only the read-only attribute"
    )]
    {
        permissions.set_readonly(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(permissions.mode() | 0o200);
    }
    fs::set_permissions(path, permissions)
}

/// Temporarily clear the read-only flag on Windows and restore it if the
/// operation fails. Skip links so we never change the target's permissions.
pub(crate) fn with_writable_entry(
    path: &Path,
    entry: Option<&fs::Metadata>,
    operation: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    #[cfg(unix)]
    let _ = (path, entry);
    #[cfg(windows)]
    if let Some(info) = entry
        .filter(|info| !super::metadata::is_link(info) && super::metadata::readonly(path, info))
    {
        clear_readonly(path)?;
        if let Err(error) = operation() {
            fs::set_permissions(path, info.permissions())?;
            return Err(error);
        }
        return Ok(());
    }
    operation()
}

pub(crate) fn copy_interruptible(
    input: &mut fs::File,
    output: &mut fs::File,
    interrupt: super::interrupt::Cancellation<'_>,
    gap_ms: u32,
) -> io::Result<()> {
    use std::io::{Read, Write};
    let mut buffer = vec![0; if gap_ms == 0 { 128 * 1024 } else { 64 * 1024 }];
    let mut first = true;
    loop {
        if interrupt.requested() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        if !first && gap_ms != 0 {
            interrupt.wait(std::time::Duration::from_millis(gap_ms.into()))?;
        }
        output.write_all(&buffer[..count])?;
        first = false;
    }
}

pub(crate) fn remove_moved_source(
    path: &Path,
    expected: super::metadata::FileIdentity,
) -> io::Result<()> {
    use super::metadata::FileIdentity;

    #[cfg(windows)]
    let file = super::windows_fs::open_for_delete(path)?;
    #[cfg(windows)]
    let actual = FileIdentity::from_file(&file)?;
    #[cfg(unix)]
    let actual = FileIdentity::at(path)?;
    if actual != expected {
        return Err(io::Error::other("Source was replaced during copy"));
    }
    #[cfg(windows)]
    return super::windows_fs::delete_open_file(&file);
    #[cfg(unix)]
    fs::remove_file(path)
}

pub(crate) fn move_entry(
    source: &Path,
    destination: &Path,
    interrupt: super::interrupt::Cancellation<'_>,
) -> io::Result<()> {
    use super::metadata::{FileIdentity, is_link};
    let error = match fs::rename(source, destination) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => error,
        Err(error) => return Err(error),
    };
    let metadata = source.symlink_metadata()?;
    let identity = FileIdentity::at(source)?;
    if is_link(&metadata) {
        copy_link(source, destination)?;
    } else if metadata.is_dir() {
        return directory::move_tree(source, destination, identity, interrupt);
    } else if metadata.is_file() {
        let staged = StagedFile::new(destination)?;
        copy_for_move(
            source,
            staged.path(),
            staged.as_file().try_clone()?,
            identity,
            interrupt,
        )?;
        #[cfg(unix)]
        {
            super::metadata::set_times(staged.as_file(), &metadata)?;
            super::metadata::copy_stored(source, staged.path(), 0, 0)?;
            staged.as_file().set_permissions(metadata.permissions())?;
        }
        staged.install_with_attributes()?;
    } else {
        return Err(error);
    }
    remove_moved_source(source, identity)
}

fn copy_for_move(
    source: &Path,
    _path: &Path,
    _output: fs::File,
    identity: super::metadata::FileIdentity,
    interrupt: super::interrupt::Cancellation<'_>,
) -> io::Result<()> {
    if interrupt.requested() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let input = fs::File::open(source)?;
    if super::metadata::FileIdentity::from_file(&input)? != identity {
        return Err(io::Error::other("Source changed before MOVE"));
    }
    #[cfg(unix)]
    {
        let mut output = _output;
        let mut input = input;
        copy_interruptible(&mut input, &mut output, interrupt, 0)?;
    }
    #[cfg(windows)]
    {
        // Use native copy to include alternate streams.
        drop(_output);
        fs::copy(source, _path)?;
    }
    Ok(())
}

pub(crate) fn copy_link(source: &Path, destination: &Path) -> io::Result<()> {
    let link = fs::read_link(source)?;
    // Build the link in a private sibling directory. A failed creation or
    // replacement leaves the previous destination intact, including dangling links.
    let staging = tempfile::tempdir_in(staged::parent(destination))?;
    let staged = staging.path().join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(link, &staged)?;
    #[cfg(windows)]
    if super::metadata::is_directory_entry(&source.symlink_metadata()?) {
        std::os::windows::fs::symlink_dir(link, &staged)?;
    } else {
        std::os::windows::fs::symlink_file(link, &staged)?;
    }
    fs::rename(staged, destination)
}

#[cfg(test)]
mod tests {
    use super::super::metadata::FileIdentity;
    use super::*;

    #[cfg(unix)]
    #[test]
    fn failed_link_replacement_preserves_the_previous_entry() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("link");
        let destination = root.path().join("destination");
        std::os::unix::fs::symlink("relative", &source)?;
        fs::create_dir(&destination)?;
        fs::write(destination.join("original"), b"keep")?;
        assert!(copy_link(&source, &destination).is_err());
        assert_eq!(fs::read(destination.join("original"))?, b"keep");
        assert_eq!(fs::read_dir(root.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn move_cleanup_preserves_a_replacement_source() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("source");
        let original = root.path().join("original");
        fs::write(&source, b"copied")?;
        let expected = FileIdentity::at(&source)?;
        fs::rename(&source, &original)?;
        fs::write(&source, b"replacement")?;

        assert!(remove_moved_source(&source, expected).is_err());
        assert_eq!(fs::read(&source)?, b"replacement");
        assert_eq!(fs::read(&original)?, b"copied");
        remove_moved_source(&original, expected)?;
        assert!(!original.exists());
        Ok(())
    }
}
