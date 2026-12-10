//! Persistent Unix storage for DOS flags that do not have a mode bit.

use std::{ffi::CString, io, os::unix::ffi::OsStrExt, path::Path};

const NAME: &std::ffi::CStr = c"user.batchnix.dosattr";

fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

/// Read an optional four-byte, little-endian attribute mask without following
/// the final symlink. Callers that want the target pass the resolved target.
pub(super) fn read(path: &Path) -> io::Result<Option<u32>> {
    let path = c_path(path)?;
    let mut value = [0; 4];
    // SAFETY: both strings are NUL-terminated and value can hold four bytes.
    let length = unsafe {
        #[cfg(target_os = "linux")]
        {
            libc::lgetxattr(
                path.as_ptr(),
                NAME.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
            )
        }
        #[cfg(target_os = "macos")]
        {
            libc::getxattr(
                path.as_ptr(),
                NAME.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
                0,
                libc::XATTR_NOFOLLOW,
            )
        }
    };
    match length {
        4 => Ok(Some(u32::from_le_bytes(value))),
        -1 => {
            let error = io::Error::last_os_error();
            #[cfg(target_os = "linux")]
            let absent = libc::ENODATA;
            #[cfg(target_os = "macos")]
            let absent = libc::ENOATTR;
            match error.raw_os_error() {
                Some(code) if code == absent || code == libc::ENOTSUP => Ok(None),
                _ => Err(error),
            }
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid DOS attribute mask",
        )),
    }
}

pub(super) fn write(path: &Path, flags: u32) -> io::Result<()> {
    let path = c_path(path)?;
    let value = flags.to_le_bytes();
    // SAFETY: the strings are NUL-terminated and value has the stated length.
    let result = unsafe {
        #[cfg(target_os = "linux")]
        {
            libc::lsetxattr(
                path.as_ptr(),
                NAME.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            )
        }
        #[cfg(target_os = "macos")]
        {
            libc::setxattr(
                path.as_ptr(),
                NAME.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                libc::XATTR_NOFOLLOW,
            )
        }
    };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
