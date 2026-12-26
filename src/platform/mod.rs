//! Host process, filesystem, and interrupt operations.

#[cfg(windows)]
pub(crate) mod code_page;
#[cfg(windows)]
pub(crate) mod console;
#[cfg(unix)]
mod dos_attributes;
pub(crate) mod interrupt;
pub(crate) mod links;
pub(crate) mod metadata;
pub(crate) mod process;
pub(crate) mod space;
pub(crate) mod time_zone;
pub(crate) mod transfer;
#[cfg(windows)]
pub(crate) mod windows_fs;
