//! Unix DOS attributes shared with Samba and flags local to Batchnix.

use std::{io, path::Path};

use super::metadata::{
    ARCHIVE, DIRECTORY, HIDDEN, NO_SCRUB, NOT_INDEXED, OFFLINE, PINNED, READONLY, SYSTEM,
    TEMPORARY, UNPINNED,
};

pub(super) const SAMBA: &str = "user.DOSATTRIB";
pub(super) const PRIVATE: &str = "user.batchnix.extra";
pub(super) const VISIBLE_DOTFILE: u32 = 1 << 31;
const SHARED: u32 = ARCHIVE | HIDDEN | SYSTEM | READONLY;
const LOCAL: u32 =
    OFFLINE | NOT_INDEXED | NO_SCRUB | PINNED | UNPINNED | TEMPORARY | VISIBLE_DOTFILE;

// Samba's librpc/idl/xattr.idl and librpc/ndr/ndr_xattr.c define the
// on-disk NDR record. Versions 4 and 5 start with an empty legacy string,
// alignment, the version repeated as a union tag, and two padding bytes.
// The next two words are valid_flags and attrib. Times follow at byte 16.
const V5_HEADER: [u8; 8] = [0, 0, 5, 0, 5, 0, 0, 0];
const VALID_ATTRIB: u8 = 1;

fn validate(bytes: &[u8]) -> io::Result<()> {
    match bytes {
        [0, _, 4, 0, 4, 0, ..] if bytes.len() == 32 => Ok(()),
        [0, _, 5, 0, 5, 0, ..] if bytes.len() == 24 => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unknown or malformed Samba DOS attributes",
        )),
    }
}

// xattr's default operations do not follow the final symlink.
fn get(path: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
    match xattr::get(path, name) {
        Err(error) if error.kind() == io::ErrorKind::Unsupported => Ok(None),
        result => result,
    }
}

#[derive(Clone, Default)]
pub(super) struct Stored {
    samba: Option<Vec<u8>>,
    private: Option<u32>,
}

impl Stored {
    pub(super) fn read(path: &Path) -> io::Result<Self> {
        let samba = get(path, SAMBA)?;
        if let Some(bytes) = &samba {
            validate(bytes)?;
        }
        let private = get(path, PRIVATE)?
            .map(|bytes| {
                bytes.try_into().map(u32::from_le_bytes).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "Invalid private DOS attributes")
                })
            })
            .transpose()?;
        Ok(Self { samba, private })
    }

    fn attributes(&self) -> u32 {
        self.samba.as_ref().map_or(0, |bytes| {
            u32::from_le_bytes(bytes[12..16].try_into().unwrap())
        })
    }

    pub(super) fn flags(&self) -> u32 {
        (self.attributes() & SHARED) | (self.private.unwrap_or(0) & LOCAL)
    }

    // Edit the destination's record in place. Copying flags must never
    // transplant another file's creation time or erase unrelated fields.
    pub(super) fn with_flags(&self, flags: u32, directory: bool) -> Self {
        let mut next = self.clone();
        let shared = flags & SHARED;
        let old = self.attributes();
        if shared != old & SHARED {
            let mut attrs = (old & !SHARED) | shared;
            if directory {
                attrs |= DIRECTORY;
            }
            let bytes = next.samba.get_or_insert_with(|| {
                let mut bytes = vec![0; 24];
                bytes[..8].copy_from_slice(&V5_HEADER);
                bytes
            });
            bytes[8] |= VALID_ATTRIB;
            bytes[12..16].copy_from_slice(&attrs.to_le_bytes());
        }
        let extra = (self.private.unwrap_or(0) & !LOCAL) | (flags & LOCAL);
        next.private = (extra != 0).then_some(extra);
        next
    }

    fn write_samba(&self, path: &Path) -> io::Result<()> {
        match &self.samba {
            Some(bytes) => xattr::set(path, SAMBA, bytes),
            None => xattr::remove(path, SAMBA),
        }
    }

    pub(super) fn replace(&self, path: &Path, previous: &Self) -> io::Result<()> {
        let shared_changed = self.samba != previous.samba;
        if shared_changed {
            self.write_samba(path)?;
        }
        if self.private != previous.private {
            let result = match self.private {
                Some(value) => xattr::set(path, PRIVATE, &value.to_le_bytes()),
                None => xattr::remove(path, PRIVATE),
            };
            if let Err(error) = result {
                // Two xattrs cannot be changed atomically. Restore the
                // original bytes if the second write fails.
                if shared_changed {
                    previous.write_samba(path)?;
                }
                return Err(error);
            }
        }
        Ok(())
    }
}
