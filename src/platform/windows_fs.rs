//! Windows filesystem calls used by the platform layer.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_HANDLE_EOF, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, ERROR_NO_TOKEN, GetLastError,
    HANDLE, INVALID_HANDLE_VALUE, LUID, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    GetNamedSecurityInfoW, SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, DuplicateTokenEx, LUID_AND_ATTRIBUTES,
    LookupAccountSidW, LookupPrivilegeValueW, OWNER_SECURITY_INFORMATION,
    SACL_SECURITY_INFORMATION, SE_PRIVILEGE_ENABLED, SE_SECURITY_NAME, SecurityImpersonation,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_PRIVILEGES,
    TokenImpersonation,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, COPYFILE_FLAGS, COPYFILE2_EXTENDED_PARAMETERS, CopyFile2, DELETE,
    FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_NORMAL, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FileDispositionInfo, FileDispositionInfoEx, FindClose,
    FindFirstFileW, FindFirstStreamW, FindNextFileW, FindNextStreamW, FindStreamInfoStandard,
    GetDiskFreeSpaceExW, GetFileInformationByHandle, GetShortPathNameW, GetVolumeInformationW,
    GetVolumePathNameW, SetFileAttributesW, SetFileInformationByHandle, WIN32_FIND_DATAW,
    WIN32_FIND_STREAM_DATA,
};

use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken, SetThreadToken,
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

pub(super) fn handle_identity(file: &std::fs::File) -> io::Result<(u32, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the live handle and info is a writable output structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((info.dwVolumeSerialNumber, index))
}

pub(super) fn open_for_delete(path: &Path) -> io::Result<std::fs::File> {
    std::fs::File::options()
        .access_mode(DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

pub(super) fn delete_open_file(file: &std::fs::File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    // SAFETY: file owns the live delete handle; the initialized buffer matches the info class.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    } != 0
    {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if !matches!(
        error.kind(),
        io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
    ) {
        return Err(error);
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the same handle remains live and the legacy info class uses this initialized buffer.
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

/// Enumerate long names in native search order, including matches found via
/// short aliases. Callers that list dot entries supply them separately.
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

pub fn owner(path: &Path) -> Option<String> {
    let path = wide_path(path);
    let mut sid = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: path is NUL-terminated, and sid and descriptor are writable
    // outputs. The unused security outputs accept null.
    let result = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut sid,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    if result != 0 {
        return None;
    }
    let mut name = [0u16; 256];
    let mut domain = [0u16; 256];
    let mut name_len = name.len() as u32;
    let mut domain_len = domain.len() as u32;
    let mut kind = 0;
    // SAFETY: sid borrows the live descriptor from the successful query.
    // The name buffers match their lengths, and kind is writable.
    let success = unsafe {
        LookupAccountSidW(
            null(),
            sid,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        )
    };
    // SAFETY: The SID lookup has finished borrowing this API-allocated descriptor.
    unsafe { LocalFree(descriptor) };
    if success == 0 {
        return None;
    }
    let name = String::from_utf16_lossy(&name[..name_len as usize]);
    let domain = String::from_utf16_lossy(&domain[..domain_len as usize]);
    Some(if domain.is_empty() {
        name
    } else {
        format!("{domain}\\{name}")
    })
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

pub fn archived(path: &Path) -> io::Result<bool> {
    use std::os::windows::fs::MetadataExt;
    Ok(path.metadata()?.file_attributes() & FILE_ATTRIBUTE_ARCHIVE != 0)
}

pub fn clear_archive(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    let attributes = path.metadata()?.file_attributes() & !FILE_ATTRIBUTE_ARCHIVE;
    set_attributes(path, attributes)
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

pub fn copy_security(source: &Path, destination: &Path, audit: bool) -> io::Result<()> {
    copy_security_parts(
        source,
        destination,
        OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
        audit,
    )
}

pub(crate) fn copy_dacl(source: &Path, destination: &Path) -> io::Result<()> {
    copy_security_parts(source, destination, DACL_SECURITY_INFORMATION, false)
}

fn copy_security_parts(
    source: &Path,
    destination: &Path,
    mut parts: u32,
    audit: bool,
) -> io::Result<()> {
    let _audit_access = audit.then(AuditAccess::enable).transpose()?;

    let source = wide_path(source);
    let destination = wide_path(destination);
    let mut owner = null_mut();
    let mut access = null_mut();
    let owner_ptr = if parts & OWNER_SECURITY_INFORMATION != 0 {
        &mut owner
    } else {
        null_mut()
    };
    let mut auditing = null_mut();
    let mut descriptor = null_mut();
    let auditing_ptr = if audit {
        parts |= SACL_SECURITY_INFORMATION;
        &mut auditing
    } else {
        null_mut()
    };
    // SAFETY: source is NUL-terminated and the requested outputs are writable.
    // auditing_ptr is null when no SACL is requested.
    let status = unsafe {
        GetNamedSecurityInfoW(
            source.as_ptr(),
            SE_FILE_OBJECT,
            parts,
            owner_ptr,
            null_mut(),
            &mut access,
            auditing_ptr,
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    // SAFETY: destination is NUL-terminated. The owner and requested ACLs
    // borrow the live descriptor returned by the successful query.
    let status = unsafe {
        SetNamedSecurityInfoW(
            destination.as_ptr(),
            SE_FILE_OBJECT,
            parts,
            owner,
            null_mut(),
            access,
            auditing,
        )
    };
    // SAFETY: The security update has finished borrowing this descriptor.
    unsafe { LocalFree(descriptor) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    Ok(())
}

// SACL access requires enabling an existing token privilege. Use a private
// impersonation token so concurrent shell commands retain their own privileges.
struct AuditAccess(Option<OwnedHandle>);

impl AuditAccess {
    fn enable() -> io::Result<Self> {
        let mut token = null_mut();
        // SAFETY: The pseudo-handle denotes the current thread and token is writable.
        let previous = if unsafe {
            OpenThreadToken(
                GetCurrentThread(),
                TOKEN_DUPLICATE | TOKEN_IMPERSONATE,
                1,
                &mut token,
            )
        } != 0
        {
            // SAFETY: The successful call returned an owned token handle.
            Some(unsafe { OwnedHandle::from_raw_handle(token) })
        } else {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_NO_TOKEN as i32) {
                return Err(error);
            }
            None
        };
        let process_token;
        let source = if let Some(previous) = &previous {
            previous
        } else {
            // SAFETY: The pseudo-handle denotes this process and token is writable.
            if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &mut token) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: The successful call returned an owned token handle.
            process_token = unsafe { OwnedHandle::from_raw_handle(token) };
            &process_token
        };
        // SAFETY: source owns a live token and token is writable.
        if unsafe {
            DuplicateTokenEx(
                source.as_raw_handle(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_IMPERSONATE,
                null(),
                SecurityImpersonation,
                TokenImpersonation,
                &mut token,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: The successful call returned a new owned token handle.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut luid = LUID::default();
        // SAFETY: SE_SECURITY_NAME is NUL-terminated and luid is writable.
        if unsafe { LookupPrivilegeValueW(null(), SE_SECURITY_NAME, &mut luid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        // SAFETY: token is live, privileges contains one entry, and the unused outputs are null.
        unsafe {
            if AdjustTokenPrivileges(
                token.as_raw_handle(),
                0,
                &privileges,
                0,
                null_mut(),
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            // AdjustTokenPrivileges can also succeed with ERROR_NOT_ALL_ASSIGNED.
            let status = GetLastError();
            if status != 0 {
                return Err(io::Error::from_raw_os_error(status as i32));
            }
            // A null thread pointer targets the calling thread, which retains the token.
            if SetThreadToken(null(), token.as_raw_handle()) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self(previous))
    }
}

impl Drop for AuditAccess {
    fn drop(&mut self) {
        let previous = self
            .0
            .as_ref()
            .map_or(null_mut(), AsRawHandle::as_raw_handle);
        // SAFETY: The previous token is still owned by the guard. A null token
        // restores the process identity when the thread had no separate token.
        if unsafe { SetThreadToken(null(), previous) } == 0 {
            std::process::abort();
        }
    }
}

/// Construct the mount-point buffer defined by MS-FSCC 2.1.2.5 and set it on
/// a newly created directory opened as a reparse point.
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
    // Offsets are in bytes from the start of the path data. Each length
    // excludes its NUL, but the print-name offset includes the first NUL.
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
