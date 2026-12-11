//! CMD's common startup switches, shared by each invocation path.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandMode {
    Run,
    KeepOpen,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(crate) enum CommandQuotes {
    Argument,
    Nested,
    Strip,
}

pub(crate) enum CmdSwitch {
    Command(CommandMode),
    Extensions(bool),
    DelayedExpansion(bool),
    Completion(bool),
    Color(u8),
    Quiet,
    OemOutput,
    UnicodeOutput,
    StripCommandQuotes,
    DisableAutoRun,
}

impl CmdSwitch {
    pub(crate) fn parse(word: &str) -> Option<Self> {
        let switch = match word.as_bytes() {
            [b'/', b'c' | b'C'] => Self::Command(CommandMode::Run),
            [b'/', b'k' | b'K'] => Self::Command(CommandMode::KeepOpen),
            [b'/', b'q' | b'Q'] => Self::Quiet,
            [b'/', b'a' | b'A'] => Self::OemOutput,
            [b'/', b'u' | b'U'] => Self::UnicodeOutput,
            [b'/', b'd' | b'D'] => Self::DisableAutoRun,
            [b'/', b's' | b'S'] => Self::StripCommandQuotes,
            [b'/', b't' | b'T', b':', a, b] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => {
                Self::Color(u8::from_str_radix(&word[3..], 16).ok()?)
            }
            [b'/', flag, b':', value @ ..]
                if matches!(flag, b'e' | b'E' | b'v' | b'V' | b'f' | b'F') =>
            {
                let enabled = match value {
                    value if value.eq_ignore_ascii_case(b"on") => true,
                    value if value.eq_ignore_ascii_case(b"off") => false,
                    _ => return None,
                };
                if flag.eq_ignore_ascii_case(&b'e') {
                    Self::Extensions(enabled)
                } else if flag.eq_ignore_ascii_case(&b'f') {
                    Self::Completion(enabled)
                } else {
                    Self::DelayedExpansion(enabled)
                }
            }
            _ => return None,
        };
        Some(switch)
    }
}

pub(crate) fn strip_command_quotes(command: &str) -> std::borrow::Cow<'_, str> {
    let Some(tail) = command.trim_start().strip_prefix('"') else {
        return std::borrow::Cow::Borrowed(command);
    };
    match tail.rsplit_once('"') {
        Some((command, "")) => std::borrow::Cow::Borrowed(command),
        Some((command, suffix)) => std::borrow::Cow::Owned([command, suffix].concat()),
        None => std::borrow::Cow::Borrowed(tail),
    }
}
