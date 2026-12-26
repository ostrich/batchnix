//! CMD echoes a formatted statement, not the line it read. Never feed
//! that formatting back into execution: even trailing spaces affect ECHO.

use super::control::{Condition, comparison, if_options};
use super::{
    Operator, PreparedFor, block_end, for_words, split_chain, split_first_raw_word, unescape_carets,
};

pub(crate) fn batch_echo(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    chain(text, &mut output, 0);
    unescape_carets(&output).into_owned()
}

fn chain(text: &str, out: &mut String, depth: usize) {
    // Limit display recursion even for malformed or unreachable statements.
    if depth >= 64 {
        out.push_str(text);
        return;
    }
    let mut previous = false;
    for (part, op) in split_chain(text, true) {
        if part.trim().is_empty() {
            continue;
        }
        if previous {
            // Both a physical newline and & are unconditional. Look at
            // the original separator rather than guessing from the group.
            out.push_str(match op {
                Operator::Always if follows_newline(text, part) => " \n ",
                Operator::Always => " & ",
                Operator::Success => " && ",
                Operator::Failure => " || ",
                Operator::Pipe => " | ",
            });
        }
        command(part.trim_start(), out, depth + 1);
        previous = true;
    }
}

fn follows_newline(text: &str, part: &str) -> bool {
    let offset = part.as_ptr().addr() - text.as_ptr().addr();
    text[..offset].ends_with('\n')
}

fn command(text: &str, out: &mut String, depth: usize) {
    if text.starts_with('@') {
        return;
    }
    let (head, tail) = split_first_raw_word(text);
    if head.eq_ignore_ascii_case("if") {
        let (fold, negate, condition) = if_options(tail);
        let (test, rest) = split_first_raw_word(condition);
        let parsed = if Condition::from_word(test).is_some() {
            let (value, body) = split_first_raw_word(rest);
            Some((format!("{test} {value}"), body))
        } else {
            comparison(condition).map(|(lhs, op, rhs, body)| {
                (format!("{lhs} {} {rhs}", op.to_ascii_uppercase()), body)
            })
        };
        if let Some((condition, body)) = parsed {
            out.push_str(head);
            if fold {
                out.push_str(" /I");
            }
            if negate {
                out.push_str(" not");
            }
            out.push_str(&format!(" {condition} "));
            chain(body, out, depth);
            return;
        }
    }
    if head.eq_ignore_ascii_case("for")
        && let Ok(operands) = PreparedFor::new(tail).operands
    {
        let (flag, rest) = split_first_raw_word(tail);
        out.push_str(head);
        out.push(' ');
        let header = if flag.starts_with('/') {
            out.push_str(&flag.to_ascii_uppercase());
            out.push(' ');
            rest
        } else {
            tail
        };
        let body = operands.body.source();
        let set = operands.set;
        let start = set.as_ptr().addr() - header.as_ptr().addr();
        out.push_str(&header[..start]);
        if flag.eq_ignore_ascii_case("/f") {
            out.push_str(set);
        } else {
            for (index, word) in for_words(set).enumerate() {
                if index > 0 {
                    out.push(' ');
                }
                out.push_str(word.source());
            }
        }
        out.push_str(&header[start + set.len()..header.len() - body.len()]);
        if body.starts_with('@') {
            out.push('@');
        }
        chain(body.trim_start_matches('@'), out, depth);
        return;
    }
    if text.starts_with('(')
        && let Some(end) = block_end(text)
    {
        let group = &text[1..end];
        let multiline = split_chain(group, true)
            .map(|(part, _)| part)
            .filter(|part| !part.trim().is_empty())
            .nth(1)
            .is_some_and(|part| follows_newline(group, part));
        out.push_str(if multiline { "(\n" } else { "(" });
        chain(group, out, depth);
        out.push_str(if multiline { "\n) " } else { ") " });
        let suffix = &text[end + 1..];
        let (word, rest) = split_first_raw_word(suffix);
        if word.eq_ignore_ascii_case("else") {
            out.push_str(&format!(" {word} "));
            chain(rest, out, depth);
        } else if !suffix.trim().is_empty() {
            simple(suffix.trim_start(), out);
        }
        return;
    }
    simple(text, out);
}

fn simple(text: &str, out: &mut String) {
    if text.contains(['<', '>'])
        && let Ok((command, redirects)) = super::parse_redirections(text)
        && !redirects.is_empty()
    {
        let command = command.trim_start();
        if !command.is_empty() {
            out.push_str(command);
            out.push(' ');
        }
        for redirect in redirects {
            out.push_str(&format!("{}{} ", redirect.fd, redirect.spelling));
        }
    } else {
        out.push_str(text);
        if text.contains(char::is_whitespace) {
            out.push(' ');
        }
    }
}
