//! Structure borrowed from percent-expanded source. FOR and delayed expansion
//! of command text and redirect operands happen when the executor reaches the atom.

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
            // A pipe chain is one operation for && and ||. The gate attached to its
            // first stage controls whether any of the stages run.
            chain.push((gate, operation));
            current = parts.next();
        }
        Self::Chain(chain)
    }
}

/// Borrowed slices retain their positions in the post-percent-expansion statement.
/// Prepare compound bodies on first use so skipped branches do not recurse.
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
    If(Box<PreparedIf<'a>>),
    For(Box<PreparedFor<'a>>),
    Error(&'static str),
}

pub(crate) struct Redirected<'a> {
    pub command: Cow<'a, str>,
    pub redirects: Vec<Redirect<'a>>,
}

pub(crate) struct Group<'a> {
    pub body: Body<'a>,
    pub redirects: Vec<Redirect<'a>>,
}

impl<'a> Atom<'a> {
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
                    return Self::Redirected(Box::new(Redirected { command, redirects }));
                }
                Err(error) => return Self::Error(error),
                _ => {}
            }
        }
        if remark && tail.trim() != "/?" {
            return Self::Empty;
        }
        if source.starts_with('(') {
            let Some(end) = block_end(source) else {
                return Self::Error("Unclosed command block");
            };
            return match parse_redirections(&source[end + 1..]) {
                Ok((tail, redirects)) if tail.trim().is_empty() => Self::Group(Box::new(Group {
                    body: Body::new(&source[1..end]),
                    redirects,
                })),
                Ok(_) => Self::Error("Unexpected text after command block"),
                Err(error) => Self::Error(error),
            };
        }
        if tail.trim() != "/?" {
            if conditional {
                return Self::If(Box::new(PreparedIf::new(tail)));
            }
            if loop_command {
                return Self::For(Box::new(PreparedFor::new(tail)));
            }
        }
        if !source.contains(['<', '>']) {
            return Self::Command(source);
        }
        match parse_redirections(source) {
            Ok((_, redirects)) if redirects.is_empty() => Self::Command(source),
            Ok((command, redirects)) => {
                Self::Redirected(Box::new(Redirected { command, redirects }))
            }
            Err(error) => Self::Error(error),
        }
    }
}
