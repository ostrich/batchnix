//! Parse the command structure after expanding %variables%. FOR variables
//! and !variables! in commands and filenames wait until execution.

use std::borrow::Cow;
use std::sync::OnceLock;

use super::args::{command_text, starts_with_help_switch};
use super::{
    Operator, PreparedFor, PreparedIf, Redirect, block_end, parse_redirections, split_chain,
    split_first_raw_word,
};

pub(crate) enum PreparedStatement<'a> {
    Single(Atom<'a>),
    Chain(Vec<(Operator, Operation<'a>)>),
}

pub(crate) enum Operation<'a> {
    Atom(Atom<'a>),
    Pipeline(Vec<Stage<'a>>),
}

pub(crate) enum Stage<'a> {
    Evaluate(Atom<'a>),
    Restart {
        source: &'a str,
        end: usize,
        text: OnceLock<Option<String>>,
    },
}

impl<'a> Stage<'a> {
    fn new(source: &'a str) -> Self {
        let source = command_text(source);
        if source.starts_with('(')
            && let Some(end) = block_end(source)
        {
            return Self::Restart {
                source,
                end,
                text: OnceLock::new(),
            };
        }
        Self::Evaluate(Atom::from_command_text(source))
    }

    pub fn restart(
        source: &str,
        end: usize,
        text: &'a OnceLock<Option<String>>,
    ) -> Option<&'a str> {
        text.get_or_init(|| super::restart_pipe_group(source, end))
            .as_deref()
    }
}

impl<'a> PreparedStatement<'a> {
    pub fn new(source: &'a str) -> Self {
        let parts = split_chain(source, true);
        #[cfg(test)]
        let parts = parts.inspect(|(part, _)| crate::shell::trace::part(source, part));
        let mut parts = parts.peekable();
        let (first, gate) = parts.next().expect("statement has at least one part");
        if parts.peek().is_none() {
            return Self::Single(Atom::new(first));
        }
        let mut chain = Vec::new();
        let mut current = Some((first, gate));
        while let Some((part, gate)) = current {
            let operation =
                if let Some((second, _)) = parts.next_if(|&(_, op)| op == Operator::Pipe) {
                    let mut stages = vec![Stage::new(part), Stage::new(second)];
                    while let Some((stage, _)) = parts.next_if(|&(_, op)| op == Operator::Pipe) {
                        stages.push(Stage::new(stage));
                    }
                    Operation::Pipeline(stages)
                } else {
                    Operation::Atom(Atom::new(part))
                };
            // In `A && B | C`, the result of A decides whether the entire
            // pipeline `B | C` runs.
            chain.push((gate, operation));
            current = parts.next();
        }
        Self::Chain(chain)
    }
}

/// Keep the body as a slice of the line after %variables% have expanded.
/// Parse it the first time it runs. A skipped branch needs no parsing,
/// and a loop can reuse the result.
pub(crate) struct Body<'a> {
    source: &'a str,
    prepared: OnceLock<PreparedStatement<'a>>,
}

impl<'a> Body<'a> {
    pub fn new(source: &'a str) -> Self {
        Self {
            source,
            prepared: OnceLock::new(),
        }
    }

    pub fn statement(&self) -> &PreparedStatement<'a> {
        self.prepared
            .get_or_init(|| PreparedStatement::new(self.source))
    }

    pub fn source(&self) -> &'a str {
        self.source
    }
}

pub(crate) enum Atom<'a> {
    Empty,
    Command(&'a str),
    Redirected(Box<Redirected<'a>>),
    Group(Box<Group<'a>>),
    If(&'a str, Box<PreparedIf<'a>>),
    For(&'a str, Box<PreparedFor<'a>>),
    Error(&'a str, &'static str),
}

pub(crate) struct Redirected<'a> {
    pub source: &'a str,
    pub command: Cow<'a, str>,
    pub redirects: Vec<Redirect<'a>>,
}

pub(crate) struct Group<'a> {
    pub source: &'a str,
    pub body: Body<'a>,
    pub redirects: Vec<Redirect<'a>>,
}

impl<'a> Atom<'a> {
    /// A plain group only organizes its children. A redirected group has
    /// its own stop before the shell opens the group's files.
    pub fn stop_source(&self) -> Option<&'a str> {
        match self {
            Self::Group(group) if group.redirects.is_empty() => None,
            _ => self.source(),
        }
    }

    pub fn source(&self) -> Option<&'a str> {
        match self {
            Self::Empty => None,
            Self::Command(s) | Self::If(s, _) | Self::For(s, _) | Self::Error(s, _) => Some(s),
            Self::Group(g) => Some(g.source),
            Self::Redirected(r) => Some(r.source),
        }
    }
    pub fn new(source: &'a str) -> Self {
        Self::from_command_text(command_text(source))
    }

    fn from_command_text(source: &'a str) -> Self {
        if source.is_empty() || source.starts_with(':') {
            return Self::Empty;
        }
        let (name, tail) = split_first_raw_word(source);
        let remark = name.eq_ignore_ascii_case("rem");
        let conditional = name.eq_ignore_ascii_case("if");
        let loop_command = name.eq_ignore_ascii_case("for");
        if (remark || conditional || loop_command)
            && starts_with_help_switch(tail)
            && tail.contains(['<', '>'])
        {
            // Strip redirects from a help request before the command grammar
            // interprets the tail as a comment, a condition, or a FOR header.
            match parse_redirections(source) {
                Ok((command, redirects)) if split_first_raw_word(&command).1.trim() == "/?" => {
                    return Self::Redirected(Box::new(Redirected {
                        source,
                        command,
                        redirects,
                    }));
                }
                Err(error) => return Self::Error(source, error),
                _ => {}
            }
        }
        if remark && tail.trim() != "/?" {
            return Self::Empty;
        }
        if source.starts_with('(') {
            let Some(end) = block_end(source) else {
                return Self::Error(source, "Unclosed command block");
            };
            return match parse_redirections(&source[end + 1..]) {
                Ok((tail, redirects)) if tail.trim().is_empty() => Self::Group(Box::new(Group {
                    source,
                    body: Body::new(&source[1..end]),
                    redirects,
                })),
                Ok(_) => Self::Error(source, "Unexpected text after command block"),
                Err(error) => Self::Error(source, error),
            };
        }
        if tail.trim() != "/?" {
            if conditional {
                return Self::If(source, Box::new(PreparedIf::new(tail)));
            }
            if loop_command {
                return Self::For(source, Box::new(PreparedFor::new(tail)));
            }
        }
        if !source.contains(['<', '>']) {
            return Self::Command(source);
        }
        match parse_redirections(source) {
            Ok((_, redirects)) if redirects.is_empty() => Self::Command(source),
            Ok((command, redirects)) => Self::Redirected(Box::new(Redirected {
                source,
                command,
                redirects,
            })),
            Err(error) => Self::Error(source, error),
        }
    }
}
