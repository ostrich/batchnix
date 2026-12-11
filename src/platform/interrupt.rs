//! Process interrupt handling and shell access.

use std::io;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn install_interrupt_handler() -> io::Result<InterruptOwner> {
    static HANDLER: OnceLock<Result<(), String>> = OnceLock::new();
    HANDLER
        .get_or_init(|| register_handler().map_err(|error| error.to_string()))
        .as_ref()
        .map(|_| InterruptOwner(&INTERRUPTED))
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

/// Owned by the interactive loop. A foreground command includes its nested
/// interpreters and every pipeline stage until they have all returned.
pub(crate) struct InterruptOwner(&'static AtomicBool);

impl InterruptOwner {
    pub(crate) fn begin_command(&mut self) -> CommandInterrupt<'_> {
        self.0.store(false, Ordering::Relaxed);
        CommandInterrupt { owner: self }
    }
}

pub(crate) struct CommandInterrupt<'a> {
    owner: &'a mut InterruptOwner,
}

impl CommandInterrupt<'_> {
    pub(crate) fn observer(&self) -> Cancellation<'static> {
        Cancellation(self.owner.0)
    }

    pub(crate) fn finish(self) -> bool {
        self.owner.0.swap(false, Ordering::Relaxed)
    }
}

/// Operations borrow a read-only view. Polling never acknowledges SIGINT.
#[derive(Clone, Copy)]
pub(crate) struct Cancellation<'a>(&'a AtomicBool);

impl Cancellation<'_> {
    pub(crate) fn disabled() -> Self {
        static DISABLED: AtomicBool = AtomicBool::new(false);
        Self(&DISABLED)
    }

    pub(crate) fn requested(self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_survive_worker_polls_until_command_completion() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let mut owner = InterruptOwner(&FLAG);
        let command = owner.begin_command();
        let observer = command.observer();
        FLAG.store(true, Ordering::Relaxed);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(move || assert!(observer.requested()));
            }
        });
        assert!(observer.requested());
        assert!(command.finish());
        assert!(!owner.begin_command().finish());
    }
}
