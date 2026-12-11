//! Persistent Unix storage for DOS flags that do not have a mode bit.

use std::{io, path::Path};

pub(super) const NAME: &str = "user.batchnix.dosattr";

/// xattr's default operations do not follow the final symlink.
pub(super) fn read(path: &Path) -> io::Result<Option<u32>> {
    match xattr::get(path, NAME) {
        Ok(Some(bytes)) => bytes
            .try_into()
            .map(u32::from_le_bytes)
            .map(Some)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid DOS attribute mask")),
        Ok(None) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::Unsupported => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn write(path: &Path, flags: u32) -> io::Result<()> {
    xattr::set(path, NAME, &flags.to_le_bytes())
}
