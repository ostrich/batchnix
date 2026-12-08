//! Host process, filesystem, and interrupt operations.

#[cfg(windows)]
pub(crate) mod code_page;
#[cfg(windows)]
pub(crate) mod console;
pub(crate) mod interrupt;
pub(crate) mod metadata;
pub(crate) mod process;
pub(crate) mod transfer;
#[cfg(windows)]
pub(crate) mod windows_fs;
