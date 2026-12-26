//! Windows filesystem calls used by the platform layer.

mod security;

pub(crate) use security::{copy_dacl, copy_security, owner};

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{
    ERROR_HANDLE_EOF, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, COPYFILE_FLAGS, COPYFILE2_EXTENDED_PARAMETERS, CopyFile2, DELETE,
    FILE_ATTRIBUTE_NORMAL, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FileDispositionInfo, FileDispositionInfoEx, FindClose,
    FindFirstFileW, FindFirstStreamW, FindNextFileW, FindNextStreamW, FindStreamInfoStandard,
    GetDiskFreeSpaceExW, GetFileInformationByHandle, GetShortPathNameW, GetVolumeInformationW,
    GetVolumePathNameW, SetFileAttributesW, SetFileInformationByHandle, WIN32_FIND_DATAW,
    WIN32_FIND_STREAM_DATA,
};

pub(super) fn same_file(left: &Path, right: &Path) -> io::Result<bool> {
    let left_id = file_identity(left)?;
    let right_id = file_identity(right)?;
    if left_id.1 == 0 || right_id.1 == 0 {
        return Ok(left.canonicalize()? == right.canonicalize()?);
    }
    Ok(left_id == right_id)
}

fn file_identity(path: &Path) -> io::Result<(u32, u64)> {
    let file = std::fs::File::options()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    handle_identity(&file)
}

pub(super) fn entry_identity(path: &Path) -> io::Result<(u32, u64)> {
    let file = std::fs::File::options()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    handle_identity(&file)
}

pub(super) fn handle_info(file: &std::fs::File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the live handle and info is a writable output structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

pub(super) fn handle_identity(file: &std::fs::File) -> io::Result<(u32, u64)> {
    let info = handle_info(file)?;
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((info.dwVolumeSerialNumber, index))
}

pub(super) fn open_for_delete(path: &Path) -> io::Result<std::fs::File> {
    std::fs::File::options()
        .access_mode(DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn set_disposition(file: &std::fs::File, flags: u32) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO_EX { Flags: flags };
    // SAFETY: file owns the live delete handle. The buffer matches FileDispositionInfoEx.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn delete_open_file(file: &std::fs::File) -> io::Result<()> {
    let flags = FILE_DISPOSITION_FLAG_DELETE
        | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
        | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE;
    match set_disposition(file, flags) {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
            ) => {}
        result => return result,
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    // SAFETY: the file owns a live handle and the buffer matches FileDispositionInfo.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

struct FileSearch(HANDLE);

impl Drop for FileSearch {
    fn drop(&mut self) {
        // SAFETY: The guard owns a successful search handle and closes it once.
        unsafe { FindClose(self.0) };
    }
}

/// Only a definite miss eliminates the directory. Preserve normal PATHEXT
/// order on hits and fall back to individual opens if listing is forbidden.
pub(crate) fn missing_program_stem(path: &Path) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, GetLastError};
    let Some(stem) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if !stem
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return false;
    }
    let mut query = wide_path(path);
    if query.len() >= 258 || query[..query.len() - 1].contains(&0) {
        return false;
    }
    query.pop();
    query.extend([b'.' as u16, b'*' as u16, 0]);
    let mut entry = WIN32_FIND_DATAW::default();
    // SAFETY: the query is NUL terminated and the output buffer lives through the call.
    let handle = unsafe { FindFirstFileW(query.as_ptr(), &mut entry) };
    if handle == INVALID_HANDLE_VALUE {
        // SAFETY: no intervening Windows call has changed the last error.
        return unsafe { GetLastError() } == ERROR_FILE_NOT_FOUND;
    }
    drop(FileSearch(handle));
    false
}

/// Return long filenames in Windows search order, even when a pattern
/// matched a short name. Callers add `.` and `..` if needed.
pub(crate) fn matching_files(directory: &Path, pattern: &str) -> io::Result<Vec<PathBuf>> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    let query = wide_path(&directory.join(pattern));
    let mut entry = WIN32_FIND_DATAW::default();
    // SAFETY: query is NUL-terminated and entry has the required type and size.
    let handle = unsafe { FindFirstFileW(query.as_ptr(), &mut entry) };
    if handle == INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Ok(Vec::new())
        } else {
            Err(error)
        };
    }
    let search = FileSearch(handle);
    let mut paths = Vec::new();
    loop {
        let name = entry
            .cFileName
            .split(|&ch| ch == 0)
            .next()
            .unwrap_or_default();
        if !matches!(name, [46] | [46, 46]) {
            paths.push(directory.join(OsString::from_wide(name)));
        }
        // SAFETY: search owns the live handle and entry is still writable.
        if unsafe { FindNextFileW(search.0, &mut entry) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                Ok(paths)
            } else {
                Err(error)
            };
        }
    }
}

pub(crate) struct Volume {
    pub drive: char,
    pub label: String,
    pub serial: u32,
    pub free_bytes: Option<u64>,
}

pub(crate) fn volume(path: &Path) -> Option<Volume> {
    let drive = match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => char::from(drive),
            _ => return None,
        },
        _ => return None,
    };
    let path = wide_path(path);
    let mut root = vec![0; 32_768];
    // SAFETY: path is NUL-terminated and root is writable for root.len() units.
    if unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
        return None;
    }
    let mut label = [0; 261];
    let mut serial = 0;
    // SAFETY: The successful lookup NUL-terminated root. label and serial are
    // writable for their declared sizes, and the unused outputs accept null.
    if unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            &mut serial,
            null_mut(),
            null_mut(),
            null_mut(),
            0,
        )
    } == 0
    {
        return None;
    }
    let mut free_bytes = 0;
    // SAFETY: root is NUL-terminated, free_bytes is writable, and the other
    // two outputs are optional.
    let available =
        unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free_bytes, null_mut(), null_mut()) } != 0;
    let label_len = label.iter().position(|&ch| ch == 0).unwrap_or(label.len());
    Some(Volume {
        drive,
        label: String::from_utf16_lossy(&label[..label_len]),
        serial,
        free_bytes: available.then_some(free_bytes),
    })
}

pub fn streams(path: &Path) -> io::Result<Vec<(String, u64)>> {
    let path = wide_path(path);
    let mut data = WIN32_FIND_STREAM_DATA::default();
    let data_ptr = (&mut data as *mut WIN32_FIND_STREAM_DATA).cast();
    // SAFETY: path is NUL-terminated. The Standard info level writes one
    // WIN32_FIND_STREAM_DATA to data_ptr.
    let handle = unsafe { FindFirstStreamW(path.as_ptr(), FindStreamInfoStandard, data_ptr, 0) };
    if handle == INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        return if matches!(error.raw_os_error(), Some(code) if code == ERROR_HANDLE_EOF as i32 || code == ERROR_INVALID_PARAMETER as i32)
        {
            Ok(Vec::new())
        } else {
            Err(error)
        };
    }
    let mut result = Vec::new();
    loop {
        let length = data
            .cStreamName
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(data.cStreamName.len());
        let name = String::from_utf16_lossy(&data.cStreamName[..length]);
        if name != "::$DATA" {
            result.push((name, data.StreamSize as u64));
        }
        // SAFETY: handle came from a successful search, and data_ptr still
        // points to the writable stream data.
        if unsafe { FindNextStreamW(handle, data_ptr) } == 0 {
            let error = io::Error::last_os_error();
            // SAFETY: This is the only close of the successful stream search.
            unsafe { FindClose(handle) };
            return if error.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) {
                Ok(result)
            } else {
                Err(error)
            };
        }
    }
}

pub(crate) fn short_path(path: &Path) -> Option<PathBuf> {
    // A missing final component still inherits the short names of its existing parents.
    let mut prefix = path;
    let mut suffix = Vec::new();
    loop {
        if let Some(mut short) = get_short_path(prefix) {
            short.extend(suffix.into_iter().rev());
            return Some(short);
        }
        suffix.push(prefix.file_name()?);
        prefix = prefix.parent()?;
    }
}

fn get_short_path(path: &Path) -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    let path = wide_path(path);
    // SAFETY: path is NUL-terminated. A null buffer and zero capacity query the size.
    let length = unsafe { GetShortPathNameW(path.as_ptr(), null_mut(), 0) };
    if length == 0 {
        return None;
    }
    let mut result = vec![0u16; length as usize];
    // SAFETY: path is still live and result has length writable UTF-16 units.
    let used = unsafe { GetShortPathNameW(path.as_ptr(), result.as_mut_ptr(), length) };
    if used == 0 || used >= length {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&result[..used as usize])))
}

pub fn short_name(path: &Path) -> Option<String> {
    get_short_path(path)?
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

pub fn decrypt(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{DecryptFileW, FILE_ATTRIBUTE_ENCRYPTED};

    if path.metadata()?.file_attributes() & FILE_ATTRIBUTE_ENCRYPTED != 0 {
        let path = wide_path(path);
        // SAFETY: path is NUL-terminated and the reserved argument is zero.
        if unsafe { DecryptFileW(path.as_ptr(), 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn copy(source: &Path, destination: &Path, flags: COPYFILE_FLAGS) -> io::Result<()> {
    let source = wide_path(source);
    let destination = wide_path(destination);
    let options = COPYFILE2_EXTENDED_PARAMETERS {
        dwSize: std::mem::size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
        dwCopyFlags: flags,
        ..Default::default()
    };
    // SAFETY: Both paths are NUL-terminated. options has the required size
    // and leaves the optional progress and cancellation pointers null.
    let status = unsafe { CopyFile2(source.as_ptr(), destination.as_ptr(), &options) };
    if status < 0 {
        let code = status as u32;
        return Err(if code & 0xffff_0000 == 0x8007_0000 {
            io::Error::from_raw_os_error((code & 0xffff) as i32)
        } else {
            io::Error::other(format!("CopyFile2 failed ({code:#010x})"))
        });
    }
    Ok(())
}

pub(crate) fn set_attributes(path: &Path, attributes: u32) -> io::Result<()> {
    let path = wide_path(path);
    let attributes = if attributes == 0 {
        FILE_ATTRIBUTE_NORMAL
    } else {
        attributes
    };
    // SAFETY: path is NUL-terminated and the attributes are passed by value.
    if unsafe { SetFileAttributesW(path.as_ptr(), attributes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Create a directory junction. Open the new directory as a reparse point
/// so we can write the target path in the format Windows expects
/// (MS-FSCC 2.1.2.5).
pub(super) fn create_junction(link: &Path, target: &Path) -> io::Result<()> {
    use std::ffi::OsString;
    use windows_sys::Win32::Storage::FileSystem::MAXIMUM_REPARSE_DATA_BUFFER_SIZE;
    use windows_sys::Win32::System::{
        IO::DeviceIoControl, Ioctl::FSCTL_SET_REPARSE_POINT,
        SystemServices::IO_REPARSE_TAG_MOUNT_POINT,
    };

    let mut parts = target.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    let drive = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
        _ => return Err(io::Error::from(io::ErrorKind::InvalidInput)),
    };
    let mut print_name = OsString::from(format!("{}:", char::from(drive)));
    print_name.push(parts.as_path());
    let mut substitute_name = OsString::from(r"\??\");
    substitute_name.push(&print_name);
    let substitute = substitute_name.encode_wide().collect::<Vec<_>>();
    let print = print_name.encode_wide().collect::<Vec<_>>();
    let substitute_bytes = substitute.len() * 2;
    let print_bytes = print.len() * 2;
    // Windows stores two UTF-16 paths back to back. The length of each
    // path excludes its terminating NUL, but the second path starts after
    // the first NUL. That adds two bytes to its offset.
    let print_offset = substitute_bytes + 2;
    let data_bytes = 8 + print_offset + print_bytes + 2;
    let buffer_bytes = 8 + data_bytes;
    if buffer_bytes > MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let mut buffer = Vec::with_capacity(buffer_bytes);
    buffer.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    for value in [
        data_bytes,
        0,
        0,
        substitute_bytes,
        print_offset,
        print_bytes,
    ] {
        buffer.extend((value as u16).to_le_bytes());
    }
    buffer.extend(
        substitute
            .into_iter()
            .chain([0])
            .chain(print)
            .chain([0])
            .flat_map(u16::to_le_bytes),
    );

    std::fs::create_dir(link)?;
    let result = std::fs::File::options()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(link)
        .and_then(|file| {
            let mut returned = 0;
            // SAFETY: file owns the live handle, buffer holds the checked
            // mount-point structure, and returned is a writable output.
            if unsafe {
                DeviceIoControl(
                    file.as_raw_handle(),
                    FSCTL_SET_REPARSE_POINT,
                    buffer.as_ptr().cast(),
                    buffer.len() as u32,
                    null_mut(),
                    0,
                    &mut returned,
                    null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    if result.is_err() {
        // Only remove the empty directory created above. Never recurse.
        let _ = std::fs::remove_dir(link);
    }
    result
}

/// Directory EAs are a packed list distinct from alternate data streams.
/// Pass the list straight back to NT without interpreting its contents.
pub(super) fn copy_directory_eas(source: &Path, target: &Path) -> io::Result<()> {
    use windows_sys::{
        Wdk::Storage::FileSystem::{NtQueryEaFile, NtSetEaFile},
        Win32::{
            Foundation::STATUS_NO_EAS_ON_FILE,
            Storage::FileSystem::{FILE_READ_EA, FILE_WRITE_EA},
            System::IO::IO_STATUS_BLOCK,
        },
    };
    let open = |path: &Path, access| {
        std::fs::File::options()
            .access_mode(access)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    };
    let input = open(source, FILE_READ_EA)?;
    // NTFS limits the list to 64 KiB. Use aligned storage for the records.
    let mut buffer = vec![0u32; 16384];
    let mut result = IO_STATUS_BLOCK::default();
    // SAFETY: synchronous handles keep the buffer and status block live for
    // both calls. No filter or index is supplied, so NT returns the full list.
    let status = unsafe {
        NtQueryEaFile(
            input.as_raw_handle(),
            &mut result,
            buffer.as_mut_ptr().cast(),
            std::mem::size_of_val(buffer.as_slice()) as u32,
            0, // ReturnSingleEntry
            std::ptr::null(),
            0,
            std::ptr::null(),
            1, // RestartScan
        )
    };
    if status == STATUS_NO_EAS_ON_FILE {
        return Ok(());
    }
    if status != 0 || result.Information > std::mem::size_of_val(buffer.as_slice()) {
        return Err(io::Error::other(format!(
            "Cannot read directory EAs ({status:#x})"
        )));
    }
    let length = result.Information as u32;
    if length == 0 {
        return Ok(());
    }
    let output = open(target, FILE_WRITE_EA)?;
    // SAFETY: length was checked against the same buffer that NT filled.
    let status = unsafe {
        NtSetEaFile(
            output.as_raw_handle(),
            &mut result,
            buffer.as_ptr().cast(),
            length,
        )
    };
    if status != 0 {
        return Err(io::Error::other(format!(
            "Cannot set directory EAs ({status:#x})"
        )));
    }
    Ok(())
}

/// An exclusive CREATE_NEW handle. Windows removes the file on close
/// unless commit clears the delete disposition. This also covers early
/// returns after an I/O error or cancellation.
pub(crate) struct NewFile(std::fs::File);

impl NewFile {
    pub(crate) fn reserve(path: &Path) -> io::Result<Option<Self>> {
        use windows_sys::Win32::Foundation::GENERIC_WRITE;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_ARCHIVE, FILE_FLAG_DELETE_ON_CLOSE,
        };
        // Request deletion at open time. Setting DeleteFile later makes
        // readers see ACCESS_DENIED instead of ROBOCOPY's SHARING_VIOLATION.
        let file = match std::fs::File::options()
            .create_new(true)
            .write(true)
            .access_mode(GENERIC_WRITE | DELETE)
            .attributes(FILE_ATTRIBUTE_ARCHIVE)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .share_mode(0)
            .open(path)
        {
            Ok(file) => file,
            // A file appeared since discovery. Never replace it on fallback.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(error),
            // The directory may allow creation without granting DELETE.
            Err(_) => return Ok(None),
        };
        Ok(Some(Self(file)))
    }

    pub(crate) fn file(&mut self) -> &mut std::fs::File {
        &mut self.0
    }

    pub(crate) fn commit(self) -> io::Result<()> {
        use windows_sys::Win32::Storage::FileSystem::FILE_DISPOSITION_FLAG_ON_CLOSE;
        // ON_CLOSE without DELETE clears the flag on this handle.
        set_disposition(&self.0, FILE_DISPOSITION_FLAG_ON_CLOSE)
    }
}

/// Query one component without opening a handle or following its final
/// reparse point. Older Windows releases lack this API. Leave failures
/// (including missing components) to the ordinary metadata path.
pub(super) fn reparse_point(path: &Path) -> Option<bool> {
    use std::sync::OnceLock;
    use windows_sys::Wdk::Storage::FileSystem::FILE_STAT_INFORMATION;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    type Query = unsafe extern "system" fn(*const u16, i32, *mut std::ffi::c_void, u32) -> i32;
    static QUERY: OnceLock<Option<Query>> = OnceLock::new();
    let query = (*QUERY.get_or_init(|| {
        // SAFETY: kernel32 stays loaded for the lifetime of the process.
        // Query matches the GetFileInformationByName ABI.
        unsafe {
            let module = GetModuleHandleW(windows_sys::w!("kernel32.dll"));
            if module.is_null() {
                return None;
            }
            let proc = GetProcAddress(module, c"GetFileInformationByName".as_ptr().cast())?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                Query,
            >(proc))
        }
    }))?;
    let name = wide_path(path);
    if name.len() >= 260 || name[..name.len() - 1].contains(&0) {
        return None;
    }
    let mut info = FILE_STAT_INFORMATION::default();
    // SAFETY: FileStatByNameInfo (0) writes one FILE_STAT_INFORMATION
    // and the NUL-terminated name outlives the synchronous call.
    let ok = unsafe {
        query(
            name.as_ptr(),
            0,
            (&raw mut info).cast(),
            size_of::<FILE_STAT_INFORMATION>() as u32,
        )
    };
    (ok != 0).then_some(info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn new_file_is_exclusive_and_rolls_back_until_committed() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("result");
        let mut pending = NewFile::reserve(&path)?.unwrap();
        pending.file().write_all(b"partial")?;
        let error = std::fs::read(&path).unwrap_err();
        assert_eq!(
            error.raw_os_error(),
            Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32)
        );
        drop(pending);
        assert!(!path.try_exists()?);

        let mut pending = NewFile::reserve(&path)?.unwrap();
        pending.file().write_all(b"complete")?;
        pending.commit()?;
        assert!(
            matches!(NewFile::reserve(&path), Err(e) if e.kind() == io::ErrorKind::AlreadyExists)
        );
        assert_eq!(std::fs::read(&path)?, b"complete");
        Ok(())
    }

    #[test]
    fn link_check_distinguishes_junctions_from_their_targets() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let target = root.path().join("target");
        let junction = root.path().join("junction");
        std::fs::create_dir(&target)?;
        create_junction(&junction, &target)?;
        assert!(crate::platform::metadata::path_is_link(&junction)?);
        assert!(!crate::platform::metadata::path_is_link(&target)?);
        std::fs::remove_dir(junction)
    }
}
