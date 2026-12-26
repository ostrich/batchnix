//! Parse redirections in the order they appear on the command line.

use std::{borrow::Cow, iter::Peekable, str::CharIndices};

use super::args::QuoteState;
use super::args::decode_operand;

#[derive(Clone, Debug)]
pub struct Redirect<'a> {
    pub fd: usize,
    // Preserve quotes and the operator for batch command echo.
    pub spelling: &'a str,
    pub target: Target<'a>,
}

#[derive(Clone, Debug)]
pub enum Target<'a> {
    Read(Cow<'a, str>),
    Write(Cow<'a, str>, bool),
    Duplicate(usize),
}
pub fn parse_redirections(input: &str) -> Result<(Cow<'_, str>, Vec<Redirect<'_>>), &'static str> {
    if !input.contains(['<', '>']) {
        return Ok((Cow::Borrowed(input), Vec::new()));
    }
    let mut result = String::with_capacity(input.len());
    let mut redirects = Vec::new();
    let mut chars = input.char_indices().peekable();
    let mut quotes = QuoteState::default();
    let mut digit = None;
    while let Some((index, ch)) = chars.next() {
        match ch {
            '^' if quotes.is_unquoted() => {
                result.push(ch);
                if let Some((_, next)) = chars.next() {
                    result.push(next);
                }
                digit = None;
            }
            '"' => {
                quotes.toggle();
                result.push(ch);
                digit = None;
            }
            '<' | '>' if quotes.is_unquoted() => {
                // In `echo 12>err`, only the 2 selects stderr. The 1 is still
                // part of the text passed to ECHO.
                let previous = digit.take();
                let fd = previous.unwrap_or(usize::from(ch == '>'));
                if previous.is_some() {
                    result.pop();
                }
                let target = parse_target(input, &mut chars, ch)?;
                let end = chars.peek().map_or(input.len(), |&(i, _)| i);
                // Whitespace separating adjacent redirects belongs to
                // neither the command nor its arguments. ECHO exposes it
                // in the file contents if we leave it in the command.
                let rest = input[end..].trim_start();
                if rest.starts_with(['>', '<'])
                    || matches!(rest.as_bytes(), [b'0'..=b'9', b'>' | b'<', ..])
                {
                    while chars.next_if(|&(_, c)| c.is_whitespace()).is_some() {}
                }
                redirects.push(Redirect {
                    fd,
                    target,
                    spelling: &input[index..end],
                });
            }
            _ => {
                digit = (quotes.is_unquoted())
                    .then(|| ch.to_digit(10))
                    .flatten()
                    .map(|n| n as usize);
                result.push(ch);
            }
        }
    }
    Ok((Cow::Owned(result), redirects))
}

fn parse_target<'a>(
    input: &'a str,
    chars: &mut Peekable<CharIndices<'a>>,
    operator: char,
) -> Result<Target<'a>, &'static str> {
    let append = operator == '>' && chars.next_if(|&(_, c)| c == '>').is_some();
    while chars.next_if(|&(_, c)| c.is_whitespace()).is_some() {}
    Ok(if chars.next_if(|&(_, c)| c == '&').is_some() {
        Target::Duplicate(
            chars
                .next()
                .and_then(|(_, c)| c.to_digit(10))
                .ok_or("Invalid redirection handle")? as usize,
        )
    } else {
        let start = chars.peek().map_or(input.len(), |&(i, _)| i);
        let mut target_quotes = QuoteState::default();
        let mut special = false;
        while let Some(&(_, next)) = chars.peek() {
            if target_quotes.is_unquoted() && (next.is_whitespace() || matches!(next, '<' | '>')) {
                break;
            }
            chars.next();
            match next {
                '"' => {
                    target_quotes.toggle();
                    special = true;
                }
                '^' if target_quotes.is_unquoted() => {
                    chars.next();
                    special = true;
                }
                _ => {}
            }
        }
        let end = chars.peek().map_or(input.len(), |&(i, _)| i);
        let raw = &input[start..end];
        let target = if special {
            Cow::Owned(decode_operand(raw))
        } else {
            Cow::Borrowed(raw)
        };
        if target.is_empty() {
            return Err("Missing redirection target");
        }
        if operator == '<' {
            Target::Read(target)
        } else {
            Target::Write(target, append)
        }
    })
}

// Find where a group's redirects end so IF can recognize the following ELSE.
// Use the same target grammar as command redirection, including quoted names.
pub(super) fn leading_redirects_end(input: &str) -> Result<usize, &'static str> {
    let mut chars = input.char_indices().peekable();
    loop {
        while chars.next_if(|&(_, ch)| ch.is_whitespace()).is_some() {}
        let Some(&(start, ch)) = chars.peek() else {
            return Ok(input.len());
        };
        if ch.is_ascii_digit() && input[start + 1..].starts_with(['<', '>']) {
            chars.next();
        }
        let Some((_, operator)) = chars.next_if(|&(_, ch)| matches!(ch, '<' | '>')) else {
            return Ok(start);
        };
        parse_target(input, &mut chars, operator)?;
    }
}
