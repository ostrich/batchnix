//! CMD syntax before execution and late expansion.

mod args;
mod cmd;
mod echo;
pub(crate) use echo::batch_echo;
mod control;
pub(crate) mod location;
mod redirect;
mod statement;
mod statement_scan;

pub(crate) use args::{
    ArgumentChar, ArgumentTail, QuoteState, argument_chars, decode_argument_words,
    decode_command_name, decode_operand, for_words, is_batch_delimiter, raw_argument_words,
    split_batch_word, split_first_raw_word, strip_outer_quotes, unescape_carets,
};
pub(crate) use cmd::{CmdSwitch, CommandMode, CommandQuotes, strip_command_quotes};
pub(crate) use control::{Condition, ForKind, PreparedFor, PreparedIf};
pub(crate) use redirect::{Redirect, Target, parse_redirections};
pub(crate) use statement::{Atom, Body, Operation, PreparedStatement, Stage};
pub(crate) use statement_scan::{
    ForSyntaxError, Operator, malformed_for, read_continuations, read_mapped, restart_mapped,
};

use args::consume_leading_word;
use statement_scan::{block_end, for_set_end, restart_pipe_group, split_chain};
