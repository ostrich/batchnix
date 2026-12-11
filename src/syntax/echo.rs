//! Format the prompt's copy of a batch command. Execution always receives
//! the original text, including trailing spaces that ECHO writes literally.

use super::{Operator, block_end, split_chain, split_first_raw_word, unescape_carets};

pub(crate) fn batch_echo(text: &str) -> String {
    let (head, tail) = split_first_raw_word(text);
    let mut output = String::new();
    let mut rest = text;
    if head.eq_ignore_ascii_case("if")
        && let Some((condition, body)) = tail.split_once('(')
    {
        let condition = condition.trim_end();
        if let Some((left, right)) = condition.split_once("==")
            && !left.contains('"')
        {
            output.push_str(&format!(
                "{head} {} == {} ",
                left.trim_end(),
                right.trim_start()
            ));
        } else {
            output.push_str(&format!("{head} {condition} "));
        }
        rest = &text[text.len() - body.len() - 1..];
    } else if head.eq_ignore_ascii_case("for")
        && let Some(end) = super::for_set_end(text)
    {
        let (word, body) = split_first_raw_word(text[end + 1..].trim_start());
        if word.eq_ignore_ascii_case("do") && body.starts_with('(') {
            output.push_str(&text[..text.len() - body.len()]);
            rest = body;
        }
    }
    while rest.starts_with('(')
        && let Some(end) = block_end(rest)
    {
        let group = &rest[1..end];
        output.push('(');
        let multiline = group.contains('\n');
        if multiline {
            output.push('\n');
        }
        let mut first = true;
        for (part, operator) in split_chain(group, true) {
            if part.trim().is_empty() {
                continue;
            }
            if !first {
                output.push_str(match operator {
                    Operator::Always if multiline => " \n ",
                    Operator::Always => " & ",
                    Operator::Success => " && ",
                    Operator::Failure => " || ",
                    Operator::Pipe => " | ",
                });
            }
            output.push_str(part.trim_start());
            output.push(' ');
            first = false;
        }
        if multiline {
            output.push('\n');
        }
        output.push(')');
        rest = &rest[end + 1..];
        let (word, body) = split_first_raw_word(rest.trim_start());
        if !word.eq_ignore_ascii_case("else") || !body.starts_with('(') {
            break;
        }
        output.push_str(&format!("  {word} "));
        rest = body;
    }
    output.push_str(rest);
    if text.contains(char::is_whitespace) {
        output.push(' ');
    }
    unescape_carets(&output).into_owned()
}
