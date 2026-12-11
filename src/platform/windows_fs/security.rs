//! Windows account names, security descriptors and scoped audit privileges.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_NO_TOKEN, GetLastError, LUID, LocalFree};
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
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken, SetThreadToken,
};

use super::wide_path;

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

// Reading or writing the audit rules (SACL) needs a privilege that may
// be disabled. Enable it on a private copy of the token for this thread
// so other commands keep their original privileges.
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
