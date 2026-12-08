//! Command handlers and registry.

mod cd_pushd_popd;
mod chcp;
mod choice;
mod cls;
mod copy;
mod del;
mod dir;
mod echo;
mod exit;
mod fc;
mod find;
mod findstr;
mod forfiles;
mod goto;
mod md;
mod more;
mod move_and_rename;
mod options;
mod pause;
mod prompt;
mod rd;
mod registry;
mod rem;
mod robocopy;
mod set;
mod setlocal_endlocal;
mod sort;
mod start;
mod timeout;
mod tree;
mod type_command;
mod ver;
mod where_command;
mod xcopy;

pub(crate) use registry::{builtin, companion, is_shell_command};
