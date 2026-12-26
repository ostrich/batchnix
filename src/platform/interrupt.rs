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

    // Record Ctrl+C immediately. If another thread handled it later, the
    // child could exit first and the interrupt could reach the next prompt.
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

/// The interactive loop owns the interrupt flag for the entire command.
/// Wait until nested shells and all pipeline stages finish before clearing it.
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

    pub(crate) fn cancel(&self) {
        self.owner.0.store(true, Ordering::Relaxed);
    }

    pub(crate) fn finish(self) -> bool {
        self.owner.0.swap(false, Ordering::Relaxed)
    }
}

/// Checking for Ctrl+C leaves the flag set so every worker can see it.
#[derive(Clone, Copy)]
pub(crate) struct Cancellation<'a>(&'a AtomicBool);

impl Cancellation<'_> {
    pub(crate) fn disabled() -> Self {
        static DISABLED: AtomicBool = AtomicBool::new(false);
        Self(&DISABLED)
    }

    /// Poll during long waits so retry delays and scheduled runs can be
    /// interrupted without waiting for the full delay to elapse.
    pub(crate) fn wait(self, duration: std::time::Duration) -> io::Result<()> {
        let start = std::time::Instant::now();
        loop {
            if self.requested() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let Some(left) = duration.checked_sub(start.elapsed()) else {
                return Ok(());
            };
            std::thread::sleep(left.min(std::time::Duration::from_millis(100)));
        }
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
