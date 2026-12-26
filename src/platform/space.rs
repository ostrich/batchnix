//! Space available to the caller on the volume containing a directory.

use std::{io, path::Path};

pub(crate) struct Space {
    pub(crate) available: u64,
    pub(crate) total: u64,
}

#[cfg(unix)]
pub(crate) fn query(directory: &Path) -> io::Result<Space> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};

    let path = CString::new(directory.as_os_str().as_bytes())?;
    let mut stats = MaybeUninit::uninit();
    // SAFETY: The path is terminated and statvfs fills the entire output on success.
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: statvfs succeeded.
    let stats = unsafe { stats.assume_init() };
    let unit = u128::from(stats.f_frsize);
    let bytes = |blocks: u128| u64::try_from(blocks * unit).unwrap_or(u64::MAX);
    Ok(Space {
        available: bytes(u128::from(stats.f_bavail)),
        total: bytes(u128::from(stats.f_blocks)),
    })
}

#[cfg(windows)]
pub(crate) fn query(directory: &Path) -> io::Result<Space> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let path: Vec<_> = directory.as_os_str().encode_wide().chain([0]).collect();
    let mut space = Space {
        available: 0,
        total: 0,
    };
    // SAFETY: The directory is NUL-terminated. Both counters are writable.
    if unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut space.available,
            &mut space.total,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(space)
}
