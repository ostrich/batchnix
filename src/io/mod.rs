//! Interpreter streams, terminal operations, and shared file I/O.

pub(crate) mod encoding;
pub(crate) mod file;
pub(crate) mod oem437;
pub(crate) mod records;
mod streams;
pub(crate) mod terminal;

pub(crate) use streams::{OutputEncoding, Stream, Streams};
