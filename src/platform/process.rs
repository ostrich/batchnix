//! Host process arguments, priority, and console setup.

use std::process::Command;

#[cfg(windows)]
pub(crate) fn command_line() -> Option<String> {
    use windows_sys::Win32::System::Environment::GetCommandLineW;

    // SAFETY: Windows owns this NUL-terminated buffer for the process lifetime.
    // Read through its terminator without modifying it.
    unsafe {
        let start = GetCommandLineW();
        if start.is_null() {
            return None;
        }
        let mut len = 0;
        while *start.add(len) != 0 {
            len += 1;
        }
        Some(String::from_utf16_lossy(std::slice::from_raw_parts(
            start, len,
        )))
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) enum Priority {
    #[default]
    Default,
    Low,
    Normal,
    High,
    Realtime,
    AboveNormal,
    BelowNormal,
}

#[cfg(windows)]
pub(crate) fn raw_arguments(process: &mut Command, argument_tail: &str) {
    use std::os::windows::process::CommandExt;
    process.raw_arg(argument_tail);
}

pub(crate) fn configure_start(_process: &mut Command, _background: bool, _priority: Priority) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{
            ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, CREATE_NEW_CONSOLE,
            CREATE_NEW_PROCESS_GROUP, HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS,
            NORMAL_PRIORITY_CLASS, REALTIME_PRIORITY_CLASS,
        };
        let console = if _background {
            CREATE_NEW_PROCESS_GROUP
        } else {
            CREATE_NEW_CONSOLE
        };
        let priority = match _priority {
            Priority::Default => 0,
            Priority::Low => IDLE_PRIORITY_CLASS,
            Priority::Normal => NORMAL_PRIORITY_CLASS,
            Priority::High => HIGH_PRIORITY_CLASS,
            Priority::Realtime => REALTIME_PRIORITY_CLASS,
            Priority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
            Priority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
        };
        _process.creation_flags(console | priority);
    }
}
