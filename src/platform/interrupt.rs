//! Process interrupt handling and shell access.

use std::io;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn install_interrupt_handler() -> io::Result<()> {
    static HANDLER: OnceLock<Result<(), String>> = OnceLock::new();
    HANDLER
        .get_or_init(|| register_handler().map_err(|error| error.to_string()))
        .as_ref()
        .map(|_| ())
        .map_err(|error| io::Error::other(error.clone()))
}

#[cfg(unix)]
fn register_handler() -> io::Result<()> {
    extern "C" fn handle_sigint(_: libc::c_int) {
        INTERRUPTED.store(true, Ordering::Relaxed);
    }

    // Publish the interrupt during signal delivery. Deferring it to another
    // thread lets the foreground child exit and the next prompt appear first.
    // SAFETY: The zeroed action gets a C-ABI handler and an initialized mask
    // before registration. The handler performs only a lock-free atomic store.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handle_sigint as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        if libc::sigemptyset(&mut action.sa_mask) == -1
            || libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) == -1
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn register_handler() -> io::Result<()> {
    ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed)).map_err(io::Error::other)
}

pub(crate) fn take_interrupt() -> bool {
    INTERRUPTED.swap(false, Ordering::Relaxed)
}

/// Concurrent stages can observe a request without consuming it on behalf
/// of the shell that owns the pipeline.
#[derive(Clone, Copy, Default)]
pub(crate) enum InterruptAccess {
    #[default]
    Consume,
    Observe,
}

impl InterruptAccess {
    pub(crate) fn requested(self) -> bool {
        match self {
            Self::Consume => take_interrupt(),
            Self::Observe => INTERRUPTED.load(Ordering::Relaxed),
        }
    }
}
