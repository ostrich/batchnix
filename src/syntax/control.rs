//! IF and FOR grammar for prepared statements.

use std::borrow::Cow;

use super::args::{QuoteState, command_text, split_caret_escaped_batch_word, unescape_carets};
use super::redirect::leading_redirects_end;
use super::statement::Body;
use super::{block_end, consume_leading_word, for_set_end, split_first_raw_word};

pub(crate) enum Condition {
    Errorlevel,
    Exist,
    Defined,
    Cmdextversion,
}

impl Condition {
    pub(super) fn from_word(word: &str) -> Option<Self> {
        if word.eq_ignore_ascii_case("errorlevel") {
            Some(Self::Errorlevel)
        } else if word.eq_ignore_ascii_case("exist") {
            Some(Self::Exist)
        } else if word.eq_ignore_ascii_case("defined") {
            Some(Self::Defined)
        } else if word.eq_ignore_ascii_case("cmdextversion") {
            Some(Self::Cmdextversion)
        } else {
            None
        }
    }
}

pub(super) fn if_options(tail: &str) -> (bool, bool, &str) {
    let (ignore_case, tail) = consume_leading_word(tail, "/i");
    let (negate, tail) = consume_leading_word(tail, "not");
    (ignore_case, negate, tail)
}

pub(crate) struct IfBranch<'a> {
    pub then: Body<'a>,
    pub otherwise: Option<Body<'a>>,
}

impl<'a> IfBranch<'a> {
    fn new(body: &'a str) -> Self {
        let command = command_text(body);
        if command.starts_with('(')
            && let Some(end) = block_end(command)
        {
            let group_end = body.len() - command.len() + end + 1;
            let tail = &body[group_end..];
            // Redirects between the closing parenthesis and ELSE belong to the
            // then branch. Preserve them when cutting the two bodies apart.
            let else_start = leading_redirects_end(tail).unwrap_or(0);
            let (otherwise, alternative) = consume_leading_word(&tail[else_start..], "else");
            if otherwise {
                return Self {
                    then: Body::new(&body[..group_end + else_start]),
                    otherwise: Some(Body::new(alternative)),
                };
            }
        }
        Self {
            then: Body::new(body),
            otherwise: None,
        }
    }
}

pub(crate) struct PreparedIf<'a> {
    pub ignore_case: bool,
    pub negate: bool,
    pub unary: Option<(Condition, &'a str, IfBranch<'a>)>,
    pub comparison: Option<(&'a str, &'a str, &'a str, IfBranch<'a>)>,
}

impl<'a> PreparedIf<'a> {
    pub fn new(tail: &'a str) -> Self {
        let (ignore_case, negate, tail) = if_options(tail);
        let (operator, rest) = split_first_raw_word(tail);
        let condition = Condition::from_word(operator);
        let unary = condition.map(|condition| {
            let (operand, body) = split_first_raw_word(rest);
            (condition, operand, IfBranch::new(body))
        });
        let comparison = if matches!(unary, Some((Condition::Errorlevel | Condition::Exist, ..))) {
            None
        } else {
            comparison(tail).map(|(left, op, right, body)| (left, op, right, IfBranch::new(body)))
        };
        Self {
            ignore_case,
            negate,
            unary,
            comparison,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForKind<'a> {
    Files,
    Directories,
    Recursive,
    Count,
    Text,
    Unsupported(&'a str),
}

pub(crate) struct ForOperands<'a> {
    pub settings: Cow<'a, str>,
    pub root: &'a str,
    pub key: char,
    pub set: &'a str,
    pub body: Body<'a>,
}

pub(crate) struct PreparedFor<'a> {
    pub kind: ForKind<'a>,
    pub operands: Result<ForOperands<'a>, &'static str>,
}

impl<'a> PreparedFor<'a> {
    pub fn new(input: &'a str) -> Self {
        let (flag, tail) = split_first_raw_word(input);
        let (kind, tail) = if flag.starts_with('/') {
            let kind = match flag.as_bytes() {
                [b'/', b'd' | b'D'] => ForKind::Directories,
                [b'/', b'r' | b'R'] => ForKind::Recursive,
                [b'/', b'l' | b'L'] => ForKind::Count,
                [b'/', b'f' | b'F'] => ForKind::Text,
                _ => ForKind::Unsupported(flag),
            };
            (kind, tail)
        } else {
            (ForKind::Files, input)
        };
        Self {
            kind,
            operands: Self::operands(kind, tail),
        }
    }

    fn operands(kind: ForKind<'a>, mut tail: &'a str) -> Result<ForOperands<'a>, &'static str> {
        let mut settings = Cow::Borrowed("");
        let mut root = "";
        if kind == ForKind::Text && !tail.starts_with('%') {
            let (arg, rest) = split_caret_escaped_batch_word(tail);
            settings = if arg.starts_with('"') {
                Cow::Borrowed(arg.trim_matches('"'))
            } else {
                unescape_carets(arg)
            };
            tail = rest;
        } else if kind == ForKind::Recursive {
            let (arg, rest) = split_first_raw_word(tail);
            if !arg.starts_with('%') {
                root = arg.trim_matches('"');
                tail = rest;
            }
        }

        let (var, tail) = split_first_raw_word(tail);
        let mut var = var.strip_prefix('%').unwrap_or("").chars();
        let key = var
            .next()
            .filter(|ch| ch.is_ascii_alphabetic() && var.next().is_none())
            .ok_or("Invalid FOR variable")?;
        let (has_in, tail) = consume_leading_word(tail, "in");
        let end = for_set_end(tail)
            .filter(|_| has_in && tail.starts_with('('))
            .ok_or("FOR requires IN (set)")?;
        let (has_do, body) = consume_leading_word(tail[end + 1..].trim_start(), "do");
        if !has_do || body.is_empty() {
            return Err("FOR requires DO command");
        }
        Ok(ForOperands {
            settings,
            root,
            key,
            set: &tail[1..end],
            body: Body::new(body),
        })
    }
}

pub(super) fn comparison(tail: &str) -> Option<(&str, &str, &str, &str)> {
    let mut quotes = QuoteState::default();
    let equal = tail.char_indices().find_map(|(index, ch)| {
        if ch == '"' {
            quotes.toggle();
        }
        (quotes.is_unquoted() && tail[index..].starts_with("==")).then_some(index)
    });
    let (first, rest) = split_first_raw_word(tail);
    let (verb, remainder) = split_first_raw_word(rest);
    if let Some(index) = equal.filter(|index| *index <= first.len() || verb.starts_with("==")) {
        let (right, body) = split_first_raw_word(tail[index + 2..].trim_start());
        return Some((tail[..index].trim_end(), "==", right, body));
    }
    let (right, body) = split_first_raw_word(remainder);
    if !first.is_empty() && !verb.is_empty() && !right.is_empty() {
        Some((first, verb, right, body))
    } else {
        None
    }
}
