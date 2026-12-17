//! Slash switches can touch the command name. Only some commands also
//! accept several switches in one word, and each has its own grammar.

use std::path::Path;

use crate::syntax::{ArgumentTail, decode_operand};

/// Recognize the complete word before splitting anything. In particular,
/// /tmp/a, /opt/bin and /EXCLUDE:/tmp/list are not groups of switches.
pub(super) fn group(word: &str, accepts: fn(&str) -> bool) -> bool {
    let Some(rest) = word.strip_prefix('/') else {
        return false;
    };
    if !rest.contains('/') || rest.contains(['^', '"']) {
        return false;
    }
    if !rest
        .split('/')
        .all(|part| !part.is_empty() && accepts(&part.to_ascii_uppercase()))
    {
        return false;
    }
    // Even a sequence of valid switches can name a Unix file. Protect
    // destinations that don't exist yet if the top-level directory does.
    !native_prefix(word)
}

pub(super) fn native_prefix(word: &str) -> bool {
    cfg!(unix)
        && word
            .strip_prefix('/')
            .and_then(|s| s.find('/'))
            .is_some_and(|end| Path::new(&word[..end + 1]).exists())
}

pub(super) fn words(
    tail: ArgumentTail<'_>,
    is_group: fn(&str) -> bool,
) -> impl Iterator<Item = &str> {
    tail.words().flat_map(move |word| {
        let mut rest = word.source();
        let split = is_group(rest);
        std::iter::from_fn(move || {
            if rest.is_empty() {
                return None;
            }
            if split && let Some(end) = rest[1..].find('/') {
                let (part, next) = rest.split_at(end + 1);
                rest = next;
                return Some(part);
            }
            Some(std::mem::take(&mut rest))
        })
    })
}

pub(super) fn arguments(tail: ArgumentTail<'_>, is_group: fn(&str) -> bool) -> Vec<String> {
    words(tail, is_group).map(decode_operand).collect()
}

// Keep DIR's invalid switch diagnostics for e.g. /B/ZZ, without
// interpreting a Unix directory name as the first switch.
pub(super) fn dir_word(word: &str) -> bool {
    let Some((first, _)) = word.strip_prefix('/').and_then(|s| s.split_once('/')) else {
        return false;
    };
    dir(&first.to_ascii_uppercase())
        && group(word, |s| {
            dir(s) || s.bytes().all(|b| b.is_ascii_alphabetic())
        })
}

fn dir(part: &str) -> bool {
    let flag = part.strip_prefix('-').unwrap_or(part);
    if flag.len() == 1 && "ABCDLNOPQRSTWX4".contains(flag) {
        return true;
    }
    let Some((key, value)) = part.split_at_checked(1) else {
        return false;
    };
    let value = value.strip_prefix(':').unwrap_or(value);
    match key {
        "A" => value.chars().all(|c| "DHRASLI-".contains(c)),
        "O" => value.chars().all(|c| "GNESD-".contains(c)),
        "T" => matches!(value, "A" | "C" | "W"),
        _ => false,
    }
}

pub(super) fn attrib(part: &str) -> bool {
    matches!(part, "S" | "D" | "L")
}

pub(super) fn del(part: &str) -> bool {
    matches!(part, "S" | "F" | "P" | "Q" | "A")
        || part
            .strip_prefix("A:")
            .is_some_and(|v| v.chars().all(|c| "DRHSALI-".contains(c)))
}

pub(super) fn rd(part: &str) -> bool {
    matches!(part, "S" | "Q")
}

pub(super) fn xcopy(part: &str) -> bool {
    matches!(
        part,
        "-I" | "-Y" | "COMPRESS" | "SPARSE" | "-SPARSE" | "NOCLONE"
    ) || part.len() == 1 && part.as_bytes()[0].is_ascii_uppercase()
        || part
            .strip_prefix("D:")
            .is_some_and(|date| date.chars().all(|c| c.is_ascii_digit() || c == '-'))
}

pub(super) fn comp(part: &str) -> bool {
    matches!(part, "A" | "D" | "L" | "C" | "OFF" | "OFFLINE" | "M")
        || part
            .strip_prefix("N=")
            .is_some_and(|n| n.parse::<i32>().is_ok())
}

pub(super) fn more(part: &str) -> bool {
    matches!(part, "E" | "S" | "C" | "P")
        || part
            .strip_prefix('T')
            .is_some_and(|n| n.parse::<usize>().is_ok())
}

pub(super) fn replace(part: &str) -> bool {
    matches!(part, "A" | "P" | "R" | "S" | "W" | "U")
}

pub(super) fn start(part: &str) -> bool {
    [
        "B",
        "WAIT",
        "I",
        "MIN",
        "MAX",
        "SEPARATE",
        "SHARED",
        "LOW",
        "NORMAL",
        "HIGH",
        "REALTIME",
        "ABOVENORMAL",
        "BELOWNORMAL",
        "D",
    ]
    .contains(&part)
}

pub(super) fn move_flag(part: &str) -> bool {
    matches!(part, "Y" | "-Y")
}

// Only a standalone /? in a recognized chain requests help. In a search
// pattern, path or option value the same bytes can be ordinary data.
pub(super) fn help(name: &str, word: &str) -> bool {
    let accepts: fn(&str) -> bool = match name {
        "DIR" => dir,
        "DEL" | "ERASE" => del,
        "RD" | "RMDIR" => rd,
        "COPY" => super::copy::switch_name,
        "MOVE" => move_flag,
        "XCOPY" => xcopy,
        _ => return false,
    };
    word.starts_with('/')
        && !native_prefix(word)
        && word.split('/').any(|part| part == "?")
        && word[1..]
            .split('/')
            .all(|part| part == "?" || accepts(&part.to_ascii_uppercase()))
}
