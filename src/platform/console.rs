//! Windows console text attributes.

use std::io::{self, Write};
use std::os::windows::io::AsRawHandle;

use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, SetConsoleTextAttribute,
};

pub(crate) fn with_text_attributes(
    stream: usize,
    output: &mut impl Write,
    attributes: u8,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let handle = match stream {
        1 => io::stdout().as_raw_handle(),
        2 => io::stderr().as_raw_handle(),
        _ => return write(output),
    };
    output.flush()?;
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: The handle comes from the process's standard streams and info is writable.
    if unsafe { GetConsoleScreenBufferInfo(handle, &mut info) } == 0
        // SAFETY: The handle is still live and the attributes are passed by value.
        || unsafe { SetConsoleTextAttribute(handle, u16::from(attributes)) } == 0
    {
        return write(output);
    }
    let result = write(output).and_then(|()| output.flush());
    // SAFETY: The same live standard handle accepts the attributes saved above.
    let restored = unsafe { SetConsoleTextAttribute(handle, info.wAttributes) };
    if restored == 0 && result.is_ok() {
        return Err(io::Error::last_os_error());
    }
    result
}
