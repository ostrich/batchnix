//! Logical statements and structural metacharacters, before late expansion.

use std::{borrow::Cow, io};

use super::args::{QuoteState, command_text, split_first_raw_word, starts_with_help_switch};
use super::control::{Condition, comparison, if_options};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Always,
    Success,
    Failure,
    Pipe,
}
pub fn split_chain(input: &str, include_pipes: bool) -> impl Iterator<Item = (&str, Operator)> {
    let mut chars = input
        .contains(['&', '|', '\n'])
        .then(|| structural_chars(input, true));
    let mut start = 0;
    let mut next = Operator::Always;
    let mut depth = 0usize;
    let mut compound = None;
    let mut finished = false;
    std::iter::from_fn(move || {
        if finished {
            return None;
        }
        if let Some(chars) = &mut chars {
            while let Some((index, ch)) = chars.next() {
                let op = match ch {
                    '(' => {
                        depth += 1;
                        continue;
                    }
                    ')' => {
                        depth = depth.saturating_sub(1);
                        continue;
                    }
                    '&' | '|' | '\n' if depth == 0 => ch,
                    _ => continue,
                };
                if op == '&' && input[..index].ends_with(['>', '<']) {
                    continue;
                }
                if include_pipes
                    && op != '\n'
                    && *compound.get_or_insert_with(|| {
                        let (name, tail) = split_first_raw_word(command_text(&input[start..index]));
                        (name.eq_ignore_ascii_case("if") || name.eq_ignore_ascii_case("for"))
                            && !starts_with_help_switch(tail)
                    })
                {
                    // Let IF or FOR parse the rest of its command, including any
                    // operators inside it. A closing parenthesis can return control
                    // to the surrounding group.
                    continue;
                }
                let double = op != '\n' && input[index + 1..].starts_with(op);
                let op = match (op, double) {
                    ('&', true) => Operator::Success,
                    ('|', true) => Operator::Failure,
                    ('|', false) => Operator::Pipe,
                    _ => Operator::Always,
                };
                if double {
                    chars.next();
                }
                if op == Operator::Pipe && !include_pipes {
                    continue;
                }
                let part = (&input[start..index], next);
                start = index + 1 + usize::from(double);
                next = op;
                compound = None;
                return Some(part);
            }
        }
        finished = true;
        Some((&input[start..], next))
    })
}

fn structural_chars(input: &str, comments: bool) -> Structure<'_> {
    let comments = comments
        && input
            .as_bytes()
            .windows(3)
            .any(|word| word.eq_ignore_ascii_case(b"rem"));
    Structure::new(input, comments)
}

#[derive(PartialEq, Eq)]
enum CommandPosition {
    Start,
    Arguments,
    ForHeader,
    ForSet(usize),
}

struct Structure<'a> {
    input: &'a str,
    chars: std::iter::Peekable<std::str::CharIndices<'a>>,
    comments: bool,
    saw_remark: bool,
    quotes: QuoteState,
    position: CommandPosition,
    text_for: bool,
    for_set_operator: Option<&'a str>,
}

impl<'a> Structure<'a> {
    fn new(input: &'a str, comments: bool) -> Self {
        Self {
            input,
            chars: input.char_indices().peekable(),
            comments,
            saw_remark: false,
            quotes: QuoteState::default(),
            position: CommandPosition::Start,
            text_for: false,
            for_set_operator: None,
        }
    }
}

impl Iterator for Structure<'_> {
    type Item = (usize, char);

    fn next(&mut self) -> Option<Self::Item> {
        while let Some((index, ch)) = self.chars.next() {
            if self.comments
                && self.position == CommandPosition::Start
                && !ch.is_whitespace()
                && ch != '@'
            {
                self.position = CommandPosition::Arguments;
                if matches!(ch, 'r' | 'R' | 'i' | 'I' | 'f' | 'F') {
                    let (word, tail) = command_head(&self.input[index..]);
                    if is_remark(word, tail) {
                        self.saw_remark = true;
                        // A remark ends at the physical newline, even after a caret.
                        while self.chars.next_if(|&(_, ch)| ch != '\n').is_some() {}
                        continue;
                    }
                    if word.eq_ignore_ascii_case("for") {
                        self.position = CommandPosition::ForHeader;
                        self.text_for = split_first_raw_word(tail).0.eq_ignore_ascii_case("/f");
                    }
                }
            }
            if self.text_for
                && matches!(self.position, CommandPosition::ForSet(_))
                && self.quotes.is_unquoted()
                && matches!(ch, '&' | '|' | '<' | '>')
                && self.for_set_operator.is_none()
            {
                // Keep the offending operator spelling for the FOR /F diagnostic.
                // Quoted or escaped operators belong to the input set.
                let tail = &self.input[index + 1..];
                let pair =
                    tail.starts_with(ch) || (matches!(ch, '<' | '>') && tail.starts_with('&'));
                let end = index + 1 + usize::from(pair);
                self.for_set_operator = Some(&self.input[index..end]);
            }
            match ch {
                '^' if self.quotes.is_unquoted() => {
                    if self.chars.next().is_none() {
                        return Some((index, ch));
                    }
                }
                '"' => self.quotes.toggle(),
                '(' if self.quotes.is_unquoted() && opens_group(self.input, index) => {
                    self.position = match self.position {
                        CommandPosition::ForHeader => CommandPosition::ForSet(1),
                        CommandPosition::ForSet(depth) => CommandPosition::ForSet(depth + 1),
                        _ => CommandPosition::Start,
                    };
                    return Some((index, ch));
                }
                ')' if self.quotes.is_unquoted() => {
                    if let CommandPosition::ForSet(depth) = self.position {
                        if depth > 1 {
                            self.position = CommandPosition::ForSet(depth - 1);
                        } else {
                            self.position = CommandPosition::Arguments;
                            let remainder = self.input[index + 1..].trim_start_matches([' ', '\t']);
                            let (word, body) = split_first_raw_word(remainder);
                            if word.eq_ignore_ascii_case("do") {
                                let body_start = self.input.len() - body.len();
                                while self.chars.next_if(|&(pos, _)| pos < body_start).is_some() {}
                                self.position = CommandPosition::Start;
                            }
                        }
                    }
                    return Some((index, ch));
                }
                '&' | '|' | '\n' if self.quotes.is_unquoted() => {
                    if !matches!(self.position, CommandPosition::ForSet(_))
                        && !(ch == '&' && self.input[..index].ends_with(['>', '<']))
                    {
                        self.position = CommandPosition::Start;
                    }
                    return Some((index, ch));
                }
                _ => {}
            }
        }
        None
    }
}

pub(crate) enum ForSyntaxError<'a> {
    UnexpectedOperator(&'a str),
    UnclosedOptions,
}

pub(crate) fn malformed_for(input: &str) -> Option<ForSyntaxError<'_>> {
    if !input
        .as_bytes()
        .windows(2)
        .any(|word| word.eq_ignore_ascii_case(b"/f"))
    {
        return None;
    }
    let mut structure = Structure::new(input, true);
    while structure.for_set_operator.is_none() && structure.next().is_some() {}
    if let Some(operator) = structure.for_set_operator {
        return Some(ForSyntaxError::UnexpectedOperator(operator));
    }
    (structure.position == CommandPosition::ForHeader
        && structure.text_for
        && !structure.quotes.is_unquoted())
    .then_some(ForSyntaxError::UnclosedOptions)
}

fn command_head(mut input: &str) -> (&str, &str) {
    input = input.split('\n').next().unwrap_or_default();
    loop {
        let (command, tail) = split_first_raw_word(input.trim_start_matches([' ', '\t', '@']));
        if !command.eq_ignore_ascii_case("if") {
            return (command, tail);
        }
        let (_, _, tail) = if_options(tail);
        let (operator, operands) = split_first_raw_word(tail);
        input = if Condition::from_word(operator).is_some() {
            split_first_raw_word(operands).1
        } else if let Some((_, _, _, body)) = comparison(tail) {
            body
        } else {
            return (command, tail);
        };
    }
}

fn is_remark(command: &str, tail: &str) -> bool {
    command.eq_ignore_ascii_case("rem") && !starts_with_help_switch(tail)
}

fn opens_group(input: &str, index: usize) -> bool {
    let prefix = &input[..index];
    let command_prefix = prefix.rsplit(['\n', '&', '|', ')']).next().unwrap_or("");
    let command_prefix = command_prefix.trim_start().trim_start_matches('@');
    if command_prefix.trim().is_empty() {
        return true;
    }
    let command = split_first_raw_word(command_prefix).0;
    if command.eq_ignore_ascii_case("echo") {
        return false;
    }
    prefix
        .trim_end_matches('@')
        .ends_with(|ch: char| ch.is_whitespace() || matches!(ch, '(' | '&' | '|'))
}

pub fn block_end(input: &str) -> Option<usize> {
    matching_parenthesis(input, true)
}

pub fn for_set_end(input: &str) -> Option<usize> {
    matching_parenthesis(input, false)
}

fn matching_parenthesis(input: &str, comments: bool) -> Option<usize> {
    let mut depth = 0usize;
    for (index, ch) in structural_chars(input, comments) {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn restart_pipe_group(input: &str, end: usize) -> Option<String> {
    restart_mapped(input, end, |_, _| {})
}

pub(crate) fn restart_mapped<'a>(
    input: &'a str,
    end: usize,
    mut record: impl FnMut(usize, &'a str),
) -> Option<String> {
    let body = &input[1..end];
    let mut structure = structural_chars(body, true);
    if structure.comments {
        while !structure.saw_remark && structure.next().is_some() {}
        if structure.saw_remark {
            // CMD puts the whole group on one line when restarting it in a
            // pipeline. REM then hides the closing `)`, so parsing fails.
            return None;
        }
    }
    let mut group = String::with_capacity(input.len());
    group.push('(');
    for (part, operator) in split_chain(body, false) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if group.len() > 1 {
            group.push_str(match operator {
                Operator::Always => "& ",
                Operator::Success => "&& ",
                Operator::Failure => "|| ",
                Operator::Pipe => unreachable!(),
            });
        }
        record(group.len(), part);
        group.push_str(part);
        group.push(' ');
    }
    group.push_str(&input[end..]);
    Some(group)
}

enum Continuation {
    Escape,
    Block,
}

impl Continuation {
    fn append(self, input: &mut String, next: &str) {
        match self {
            Self::Escape => {
                input.pop();
            }
            Self::Block => input.push('\n'),
        }
        input.push_str(next);
    }
}

#[derive(Default)]
struct StatementScanner {
    scanned: usize,
    depth: usize,
}

impl StatementScanner {
    fn continuation(&mut self, input: &str) -> Option<Continuation> {
        if self.scanned == 0 && input.trim_start_matches([' ', '\t', '@']).starts_with(':') {
            return None;
        }
        let mut depth = self.depth;
        let mut structure = Structure::new(&input[self.scanned..], true);
        for (_, ch) in &mut structure {
            match ch {
                '^' => return Some(Continuation::Escape),
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if depth == 0 {
            return None;
        }
        if structure.quotes.is_unquoted()
            && matches!(
                structure.position,
                CommandPosition::Start | CommandPosition::Arguments
            )
            && !input.trim_end().ends_with(')')
        {
            // Save our place only when the next line can be read on its own.
            // If a quote, escape or FOR list continues across lines, we need
            // to scan again from the last safe position.
            self.scanned = input.len();
            self.depth = depth;
        }
        Some(Continuation::Block)
    }
}

/// Returns false if the input ends while the statement still needs a line.
/// Batch files and redirected input execute the partial text at EOF. The
/// interactive prompt discards it.
pub(crate) fn read_continuations<T: AsRef<str>>(
    text: &mut Cow<'_, str>,
    read_line: impl FnMut() -> io::Result<Option<T>>,
) -> io::Result<bool> {
    read_mapped(text, read_line, |_| {})
}

pub(crate) fn read_mapped<T: AsRef<str>>(
    text: &mut Cow<'_, str>,
    mut read_line: impl FnMut() -> io::Result<Option<T>>,
    mut record: impl FnMut(usize),
) -> io::Result<bool> {
    let mut scanner = StatementScanner::default();
    while let Some(continuation) = scanner.continuation(text) {
        let Some(line) = read_line()? else {
            return Ok(false);
        };
        continuation.append(text.to_mut(), line.as_ref());
        record(text.len() - line.as_ref().len());
    }
    Ok(true)
}
