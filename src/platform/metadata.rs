//! Host file identity, ownership, and attributes.

use std::{fs, io, path::Path};

#[cfg(unix)]
use super::dos_attributes::{Stored, VISIBLE_DOTFILE};

#[cfg(windows)]
pub(crate) use super::windows_fs::{short_name, streams as alternate_streams, volume};

/// Return `None` only for a missing entry. A link still exists when
/// its target is missing. Report other lookup errors to the caller.
pub(crate) fn existing_entry(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Cache Unix account lookups only for the lifetime of one DIR listing.
#[derive(Default)]
pub(crate) struct Owners {
    #[cfg(unix)]
    names: std::collections::HashMap<u32, String>,
}

impl Owners {
    pub(crate) fn name(&mut self, path: &Path, metadata: &fs::Metadata) -> String {
        #[cfg(windows)]
        {
            let _ = metadata;
            super::windows_fs::owner(path).unwrap_or_else(|| "...".into())
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let _ = path;
            self.names
                .entry(metadata.uid())
                .or_insert_with_key(|id| {
                    let uid = id.to_string();
                    std::process::Command::new("id")
                        .args(["-nu", &uid])
                        .output()
                        .ok()
                        .filter(|output| output.status.success())
                        .map(|output| String::from_utf8_lossy(&output.stdout).trim().into())
                        .unwrap_or(uid)
                })
                .clone()
        }
    }
}

/// Would a rename use the same directory entry for both names?
/// Resolve links in the parent directories, then compare the final names
/// without following them. Renaming a link moves the link itself.
pub(crate) fn same_entry(left: &Path, right: &Path) -> io::Result<bool> {
    if left == right {
        return Ok(true);
    }
    let (Some(a), Some(b)) = (left.file_name(), right.file_name()) else {
        return Ok(false);
    };
    if !a.eq_ignore_ascii_case(b)
        || left.parent().unwrap().canonicalize()? != right.parent().unwrap().canonicalize()?
    {
        return Ok(false);
    }
    if a == b {
        return Ok(true);
    }
    // On a case-sensitive disk, `A` and `a` can be two names for the
    // same file. Check the directory before treating them as one name.
    if FileIdentity::at(left)? != FileIdentity::at(right)? {
        return Ok(false);
    }
    let (mut found_a, mut found_b) = (false, false);
    for entry in left.parent().unwrap().read_dir()? {
        let name = entry?.file_name();
        found_a |= name == a;
        found_b |= name == b;
        if found_a && found_b {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn readonly(path: &Path, metadata: &fs::Metadata) -> bool {
    dos_attributes(path, metadata) & READONLY != 0
}

#[cfg(unix)]
/// ATTRIB uses the owner's write bit on Unix. Group and other users
/// may still have write access when the DOS read-only flag is set.
fn mode_readonly(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o200 == 0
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FileIdentity(u64, u64);

impl FileIdentity {
    pub(crate) fn same_volume(self, other: Self) -> bool {
        self.0 == other.0
    }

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

pub(crate) fn path_is_link(path: &Path) -> io::Result<bool> {
    #[cfg(windows)]
    if let Some(link) = super::windows_fs::reparse_point(path) {
        return Ok(link);
    }
    Ok(existing_entry(path)?.as_ref().is_some_and(is_link))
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

pub(crate) fn set_times(file: &fs::File, metadata: &fs::Metadata) -> io::Result<()> {
    let times = fs::FileTimes::new()
        .set_modified(metadata.modified()?)
        .set_accessed(metadata.accessed()?);
    #[cfg(windows)]
    let times = {
        use std::os::windows::fs::FileTimesExt;
        times.set_created(metadata.created()?)
    };
    file.set_times(times)
}

pub(crate) fn copy_times(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    let mut open = fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
        };
        open.access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    #[cfg(unix)]
    open.read(true);
    set_times(&open.open(path)?, metadata)
}

pub(crate) fn archived(path: &Path) -> io::Result<bool> {
    Ok(dos_attributes(path, &path.metadata()?) & ARCHIVE != 0)
}

pub(crate) fn clear_archive(path: &Path) -> io::Result<()> {
    clear_dos_flag(path, &path.symlink_metadata()?, ARCHIVE)
}

pub(crate) fn clear_dos_flag(path: &Path, info: &fs::Metadata, flag: u32) -> io::Result<()> {
    let flags = dos_attributes(path, info);
    update_dos_attributes(path, info, flags, flags & !flag, 0)
}

// A filesystem can support ordinary writes without supporting user
// attributes. Only explicit requests to change attributes should fail.
pub(crate) fn mark_archived(path: &Path, info: &fs::Metadata) {
    let old = dos_attributes(path, info);
    let _ = update_dos_attributes(path, info, old, old | ARCHIVE, 0);
}

#[cfg(unix)]
pub(crate) fn mark_written(path: &Path) {
    if let Ok(info) = path.symlink_metadata()
        && info.is_file()
    {
        mark_archived(path, &info);
    }
}

/// A normal copy follows source links. Copy the target's flags as well.
/// Never change permissions through a destination link after the write.
#[cfg(unix)]
pub(crate) fn copied_file(source: &Path, destination: &Path) -> io::Result<()> {
    if destination.is_symlink() || !destination.is_file() {
        return Ok(());
    }
    let resolved;
    let source = if source.is_symlink() {
        resolved = source.canonicalize()?;
        resolved.as_path()
    } else {
        source
    };
    copy_stored(source, destination, ARCHIVE, 0)
}

/// Copy only stored flags. A leading dot is a property of the
/// destination name and must not become a permanent hidden flag on a copy.
#[cfg(unix)]
pub(crate) fn copy_stored(source: &Path, path: &Path, add: u32, remove: u32) -> io::Result<()> {
    let info = path.symlink_metadata()?;
    if is_link(&info) {
        return Err(io::Error::other("Cannot set metadata through a link"));
    }
    let stored = Stored::read(source)?.flags();
    let previous = Stored::read(path)?;
    let mut flags = (stored | add) & !remove;
    if remove & HIDDEN != 0 {
        flags |= VISIBLE_DOTFILE;
    }
    if flags & HIDDEN != 0 {
        flags &= !VISIBLE_DOTFILE;
    }
    if flags != previous.flags() {
        let protected = mode_readonly(&info);
        if protected {
            super::transfer::clear_readonly(path)?;
        }
        let result = previous
            .with_flags(flags, info.is_dir())
            .replace(path, &previous);
        if protected {
            fs::set_permissions(path, info.permissions())?;
        }
        // An implicit archive bit should not prevent a plain data copy to
        // a filesystem without extended attributes.
        if let Err(error) = result
            && !(error.kind() == io::ErrorKind::Unsupported && flags == ARCHIVE && stored == 0)
        {
            return Err(error);
        }
    }
    Ok(())
}

pub(crate) fn set_copy_attributes(
    path: &Path,
    source: &Path,
    metadata: &fs::Metadata,
    add: u32,
    remove: u32,
) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        copy_stored(source, path, add, remove)?;
        let mut permissions = metadata.permissions();
        if !metadata.is_dir() {
            if remove & READONLY != 0 {
                permissions.set_mode(permissions.mode() | 0o200);
            } else if add & READONLY != 0 {
                permissions.set_mode(permissions.mode() & !0o200);
            }
        }
        fs::set_permissions(path, permissions)
    }
    #[cfg(windows)]
    {
        const SETTABLE: u32 =
            ARCHIVE | HIDDEN | SYSTEM | NOT_INDEXED | OFFLINE | READONLY | TEMPORARY;
        super::windows_fs::set_attributes(
            path,
            ((dos_attributes(source, metadata) | add) & !remove) & SETTABLE,
        )
    }
}

pub(crate) const READONLY: u32 = 0x0001;
pub(crate) const HIDDEN: u32 = 0x0002;
pub(crate) const SYSTEM: u32 = 0x0004;
pub(crate) const DIRECTORY: u32 = 0x0010;
pub(crate) const ARCHIVE: u32 = 0x0020;
pub(crate) const TEMPORARY: u32 = 0x0100;
pub(crate) const REPARSE: u32 = 0x0400;
pub(crate) const COMPRESSED: u32 = 0x0800;
pub(crate) const OFFLINE: u32 = 0x1000;
pub(crate) const NOT_INDEXED: u32 = 0x2000;
pub(crate) const ENCRYPTED: u32 = 0x4000;
pub(crate) const INTEGRITY: u32 = 0x8000;
pub(crate) const NO_SCRUB: u32 = 0x0002_0000;
pub(crate) const PINNED: u32 = 0x0008_0000;
pub(crate) const UNPINNED: u32 = 0x0010_0000;

pub(crate) fn dos_attributes(path: &Path, metadata: &fs::Metadata) -> u32 {
    file_attributes(path, metadata, true)
}

#[cfg(unix)]
fn is_dotfile(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

pub(crate) fn file_attributes(path: &Path, metadata: &fs::Metadata, hide_dotfiles: bool) -> u32 {
    #[cfg(windows)]
    {
        let _ = (path, hide_dotfiles);
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes()
    }
    #[cfg(unix)]
    {
        let stored = Stored::read(path).unwrap_or_default().flags();
        let mut flags = stored & !VISIBLE_DOTFILE;
        if hide_dotfiles && stored & VISIBLE_DOTFILE == 0 && is_dotfile(path) {
            flags |= HIDDEN;
        }
        if metadata.is_dir() {
            flags |= DIRECTORY;
        } else if metadata.is_symlink() {
            flags |= REPARSE;
        } else if mode_readonly(metadata) {
            flags |= READONLY;
        }
        flags
    }
}

/// Change only the requested flags. A symlink path changes the link itself.
/// Resolve the path first to change the target.
pub(crate) fn update_dos_attributes(
    path: &Path,
    metadata: &fs::Metadata,
    old: u32,
    new: u32,
    explicit: u32,
) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
        let _ = (metadata, explicit);
        if old == new {
            return Ok(());
        }
        super::windows_fs::set_attributes(path, new & !FILE_ATTRIBUTE_NORMAL)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let changed = (old ^ new) | (explicit & (READONLY | HIDDEN));
        if changed == 0 {
            return Ok(());
        }
        let chmod = !metadata.is_dir() && changed & READONLY != 0;
        if chmod && metadata.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Symbolic link permissions",
            ));
        }
        let original_mode = metadata.permissions().mode();
        let desired_mode = if !chmod {
            original_mode
        } else if new & READONLY == 0 {
            original_mode | 0o200
        } else {
            original_mode & !0o200
        };
        let set_mode = |mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
        let stored = Stored::read(path)?;
        let mut flags = (stored.flags() & !changed) | (new & changed);
        // Only a visible dotfile needs extra state. An ordinary hidden
        // file is fully described by Samba's H bit.
        if explicit & HIDDEN != 0 {
            flags &= !VISIBLE_DOTFILE;
            if new & HIDDEN == 0 && is_dotfile(path) {
                flags |= VISIBLE_DOTFILE;
            }
        }
        let updated = stored.with_flags(flags, metadata.is_dir());
        let mut current_mode = original_mode;
        let mut write = updated.replace(path, &stored);
        if write
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
            && original_mode & 0o200 == 0
            && !metadata.is_symlink()
        {
            // Linux needs write access to change user extended attributes.
            // If we temporarily allow writes, restore the old permissions on
            // failure or when the file should remain read-only.
            current_mode = original_mode | 0o200;
            set_mode(current_mode)?;
            write = updated.replace(path, &stored);
        }
        if let Err(error) = write {
            // File R can still be represented by permissions alone.
            if error.kind() == io::ErrorKind::Unsupported && chmod && changed == READONLY {
                return set_mode(desired_mode);
            }
            if current_mode != original_mode {
                set_mode(original_mode)?;
            }
            return Err(error);
        }
        if current_mode != desired_mode
            && let Err(error) = set_mode(desired_mode)
        {
            let _ = stored.replace(path, &updated);
            if current_mode != original_mode {
                set_mode(original_mode)?;
            }
            return Err(error);
        }
        Ok(())
    }
}

/// ROBOCOPY /DCOPY:E is best effort. Unix exposes several privileged
/// namespaces. Copy only user data and leave DOS flags to /DCOPY:A.
pub(crate) fn copy_directory_eas(source: &Path, target: &Path) {
    #[cfg(windows)]
    let _ = super::windows_fs::copy_directory_eas(source, target);
    #[cfg(unix)]
    if let Ok(names) = xattr::list(source) {
        for name in names {
            if name.as_encoded_bytes().starts_with(b"user.")
                && name != super::dos_attributes::SAMBA
                && name != super::dos_attributes::PRIVATE
                && let Ok(Some(value)) = xattr::get(source, &name)
            {
                let _ = xattr::set(target, &name, &value);
            }
        }
    }
}
