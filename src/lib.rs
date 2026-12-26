//! Batchnix interpreter and command-line entry point.

mod calendar;
mod cli;
mod commands;
mod debugger;
mod filesystem;
mod io;
mod platform;
mod shell;
mod syntax;

pub use cli::run_cli;
