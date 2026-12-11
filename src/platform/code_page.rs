//! Native Windows code-page conversion for external file formats.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Globalization::{
    CP_UTF8, GetACP, GetOEMCP, MB_ERR_INVALID_CHARS, MultiByteToWideChar, WideCharToMultiByte,
};
use windows_sys::Win32::System::Console::GetConsoleOutputCP;

pub(crate) fn console_output_code_page() -> Option<u32> {
    // SAFETY: The query takes no pointers or handles. Zero means no console is available.
    let page = unsafe { GetConsoleOutputCP() };
    (page != 0).then_some(page)
}

pub(crate) fn legacy_console_code_page() -> u32 {
    // SAFETY: These calls query system code pages without taking pointers or handles.
    unsafe {
        match console_output_code_page() {
            None => GetOEMCP(),
            // The stock legacy job format uses the ANSI page on a UTF-8 console.
            Some(CP_UTF8) => GetACP(),
            Some(page) => page,
        }
    }
}

pub(crate) fn ansi_code_page() -> u32 {
    // SAFETY: The query takes no pointers or handles.
    unsafe { GetACP() }
}

/// Windows COMP /A displays one byte at a time using the console's code
/// page. On a UTF-8 console, it uses the byte value as a Unicode code point
/// even if the byte is part of a longer UTF-8 sequence.
pub(crate) fn console_byte(byte: u8) -> Option<char> {
    // SAFETY: GetOEMCP takes no pointers or handles.
    let page = console_output_code_page().unwrap_or_else(|| unsafe { GetOEMCP() });
    if page == CP_UTF8 {
        return Some(char::from(byte));
    }

    let mut wide = 0;
    // SAFETY: The input byte and output code unit are live for the call.
    let count = unsafe {
        MultiByteToWideChar(
            page,
            MB_ERR_INVALID_CHARS,
            &raw const byte,
            1,
            &raw mut wide,
            1,
        )
    };
    (count == 1)
        .then(|| char::from_u32(u32::from(wide)))
        .flatten()
}

pub(crate) fn decode(bytes: &[u8], page: u32) -> io::Result<String> {
    if bytes.is_empty() {
        return Ok(String::new());
    }
    let capacity = length(bytes.len())?;
    let mut wide = vec![0; bytes.len()];
    // SAFETY: Both buffers are valid for the supplied counts and do not overlap.
    let count = unsafe {
        MultiByteToWideChar(
            page,
            0,
            bytes.as_ptr(),
            capacity,
            wide.as_mut_ptr(),
            capacity,
        )
    };
    if count == 0 {
        return Err(io::Error::last_os_error());
    }
    String::from_utf16(&wide[..count as usize])
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub(crate) fn encode(text: &str, page: u32) -> io::Result<Vec<u8>> {
    let bytes = encode_lossy(text, page)?;
    if decode(&bytes, page)? != text {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Text cannot be represented in the active code page",
        ));
    }
    Ok(bytes)
}

pub(crate) fn encode_lossy(text: &str, page: u32) -> io::Result<Vec<u8>> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let wide: Vec<_> = text.encode_utf16().collect();
    let count = length(wide.len())?;
    // SAFETY: A null output with zero capacity queries the storage required by the input.
    let capacity = unsafe {
        WideCharToMultiByte(
            page,
            0,
            wide.as_ptr(),
            count,
            null_mut(),
            0,
            null(),
            null_mut(),
        )
    };
    if capacity == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut bytes = vec![0; capacity as usize];
    // SAFETY: The output has the capacity returned by the size query for this input.
    let written = unsafe {
        WideCharToMultiByte(
            page,
            0,
            wide.as_ptr(),
            count,
            bytes.as_mut_ptr(),
            capacity,
            null(),
            null_mut(),
        )
    };
    if written == 0 {
        return Err(io::Error::last_os_error());
    }
    bytes.truncate(written as usize);
    Ok(bytes)
}

fn length(count: usize) -> io::Result<i32> {
    i32::try_from(count).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}
