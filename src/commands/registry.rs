//! Command inventory, dispatch, and help. Parser-owned statements dispatch separately.

use std::io;

use super::{
    attrib, cd_pushd_popd, chcp, choice, cls, comp, compact, copy, del, dir, echo, exit, fc, find,
    findstr, forfiles, goto, md, mklink, more, move_and_rename, pause, prompt, rd, rem, robocopy,
    set, setlocal_endlocal, sort, start, timeout, tree, type_command, ver, where_command, xcopy,
};
use crate::io::{OutputEncoding, Streams};
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::{self, ArgumentTail};

pub(crate) fn is_shell_command(name: &str) -> bool {
    uppercase(name, &mut [0; NAME_CAPACITY])
        .and_then(lookup)
        .is_some()
}

/// Only split a literal command prefix. Quoted names, escaped separators
/// and explicit paths must still go through ordinary program lookup.
pub(crate) fn attached_command(word: &str) -> Option<&str> {
    let (name, suffix) = word.split_once('/')?;
    if name.is_empty() || suffix.is_empty() {
        return None;
    }
    let mut buffer = [0; NAME_CAPACITY + 4];
    let upper = uppercase(name, &mut buffer)?;
    if matches!(upper, "CMD" | "CMD.EXE") {
        return Some(name);
    }
    let base = companion_name(upper);
    let entry = lookup(base)?;
    if base != upper && entry.kind != Kind::Companion {
        return None;
    }
    let option = &word[name.len()..];
    if suffix == "?" || suffix.contains('?') && compact::help(base, option) {
        return Some(name);
    }

    // A misspelled program path such as del/tmp must never turn into
    // a request to operate on /tmp. Validate file-changing commands
    // before passing an attached slash to their argument parsers.
    let flags = |accepts: fn(&str) -> bool| {
        if suffix.contains('/') {
            compact::group(option, accepts)
        } else {
            accepts(&suffix.to_ascii_uppercase())
        }
    };
    let allowed = match entry.names[0] {
        "DEL" => flags(compact::del),
        "RD" => flags(compact::rd),
        "MOVE" => compact::move_flag(&suffix.to_ascii_uppercase()),
        "COPY" => flags(copy::switch_name),
        "XCOPY" => flags(compact::xcopy) || suffix.to_ascii_uppercase().starts_with("EXCLUDE:"),
        "MKLINK" => matches!(suffix.to_ascii_uppercase().as_str(), "D" | "H" | "J"),
        "REPLACE" => flags(compact::replace),
        "SET" => suffix.starts_with(['a', 'A', 'p', 'P']),
        "CD" => suffix.starts_with(['d', 'D']) && !suffix.contains('/'),
        "DATE" | "TIME" => suffix.eq_ignore_ascii_case("t"),
        "EXIT" => suffix.eq_ignore_ascii_case("b"),
        "SHIFT" => suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit(),
        "DIR" => !compact::native_prefix(option),
        "START" => !suffix.contains('/') || flags(compact::start),
        "ATTRIB" => flags(compact::attrib),
        "SUBST" => suffix.eq_ignore_ascii_case("d"),
        "ROBOCOPY" => robocopy::switch(option),
        _ => entry.kind == Kind::Companion,
    };
    allowed.then_some(name)
}

fn companion_name(name: &str) -> &str {
    match name {
        "CHCP.COM" => "CHCP",
        "MORE.COM" => "MORE",
        "TREE.COM" => "TREE",
        _ => name.strip_suffix(".EXE").unwrap_or(name),
    }
}

pub(crate) fn builtin(
    shell: &mut Shell,
    name: &str,
    argument_tail: ArgumentTail<'_>,
    source: &str,
    streams: &mut Streams,
) -> Option<ExecutionResult> {
    // PATH accepts an attached assignment or a lone semicolon to clear it.
    if source
        .get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("path"))
        && source[4..].starts_with([';', '='])
    {
        return Some(invoke(
            &PATH,
            "PATH",
            shell,
            ArgumentTail::new(&source[4..]),
            streams,
        ));
    }
    // ECHO punctuation is decided from the original (late-expanded) command.
    let source = source.trim_start();
    if source
        .get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("echo"))
        && let Some(suffix) = source.get(4..)
        && suffix.starts_with(['.', ':', '/', '('])
    {
        if suffix.trim_end() == "/?" {
            return Some(invoke(
                &ECHO,
                "ECHO",
                shell,
                ArgumentTail::new("/?"),
                streams,
            ));
        }
        return Some(
            streams
                .write_stdout_line(&syntax::unescape_carets(&suffix[1..]))
                .and_then(|_| shell.succeed_preserving_errorlevel()),
        );
    }
    let mut buffer = [0; NAME_CAPACITY];
    let name = uppercase(name, &mut buffer)?;
    let entry = lookup(name).filter(|entry| entry.kind == Kind::Builtin)?;
    Some(invoke(entry, name, shell, argument_tail, streams))
}

pub(crate) fn companion(
    shell: &mut Shell,
    name: &str,
    argument_tail: ArgumentTail<'_>,
    streams: &mut Streams,
) -> Option<ExecutionResult> {
    let mut buffer = [0; NAME_CAPACITY + ".EXE".len()];
    let name = uppercase(name, &mut buffer)?;
    let name = companion_name(name);
    let entry = lookup(name).filter(|entry| entry.kind == Kind::Companion)?;
    if streams.output_encoding != OutputEncoding::Default {
        let mut streams = streams.clone();
        streams.output_encoding = OutputEncoding::Default;
        Some(invoke(entry, name, shell, argument_tail, &mut streams))
    } else {
        Some(invoke(entry, name, shell, argument_tail, streams))
    }
}

fn show_help(shell: &mut Shell, argument_tail: &str, streams: &mut Streams) -> ExecutionResult {
    if argument_tail.trim().is_empty() {
        for (kind, heading) in [
            (Kind::Builtin, "Shell commands"),
            (Kind::Companion, "Bundled companion commands"),
        ] {
            let mut names: Vec<_> = ALL
                .iter()
                .filter(|entry| entry.kind == kind)
                .flat_map(|entry| entry.names.iter().copied())
                .collect();
            names.sort_unstable();
            streams.write_stdout_line(heading)?;
            streams.write_stdout_line(&names.join(" "))?;
        }
    } else {
        let name = argument_tail.trim().to_ascii_uppercase();
        let Some(entry) = lookup(&name) else {
            streams.write_stdout_line(&format!(
                "This command is not supported by the help utility.  Try \"{} /?\".",
                argument_tail.trim()
            ))?;
            return shell.succeed_preserving_errorlevel();
        };
        write_help(entry, streams)?;
        return shell.complete_with_status(entry.help_status);
    }
    shell.succeed_preserving_errorlevel()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Builtin,
    Companion,
}

type Handler = fn(&mut Shell, &str, ArgumentTail<'_>, &mut Streams) -> ExecutionResult;

struct Command {
    kind: Kind,
    names: &'static [&'static str],
    run: Handler,
    usage_status: i32,
    help_status: i32,
    help_anywhere: bool,
    help: &'static str,
}

macro_rules! handler {
    ($handler:path, grouped($grammar:ident)) => {
        |shell, _, tail, streams| {
            $handler(
                shell,
                compact::arguments(tail, |word| compact::group(word, compact::$grammar)),
                streams,
            )
        }
    };
    ($handler:path, decoded) => {
        |shell, _, tail, streams| $handler(shell, tail.decoded(), streams)
    };
    ($handler:path, words) => {
        |shell, _, argument_tail, streams| $handler(shell, argument_tail, streams)
    };
    ($handler:path, raw) => {
        |shell, _, tail, streams| $handler(shell, tail.source(), streams)
    };
    ($handler:path, rd) => {
        |shell, name, tail, streams| {
            $handler(
                shell,
                name,
                compact::arguments(tail, |word| compact::group(word, compact::rd)),
                streams,
            )
        }
    };
    ($handler:path, named_decoded) => {
        |shell, name, tail, streams| $handler(shell, name, tail.decoded(), streams)
    };
    ($handler:path, raw_no_streams) => {
        |shell, _, argument_tail, _| $handler(shell, argument_tail.source())
    };
}

macro_rules! help_anywhere {
    () => {
        false
    };
    (anywhere) => {
        true
    };
}

macro_rules! commands {
    ($($id:ident: $kind:ident $first:literal $(| $alias:literal)* =>
       $handler:path => $view:ident $(($grammar:ident))?, $usage_status:expr, $help_status:expr, $help:literal $(, $help_position:ident)?;)*) => {
        $(static $id: Command = Command {
            kind: Kind::$kind,
            names: &[$first, $($alias),*],
            run: handler!($handler, $view $(($grammar))?),
            usage_status: $usage_status,
            help_status: $help_status,
            help_anywhere: help_anywhere!($($help_position)?),
            help: include_str!($help),
        };)*
        const ALL: &[&Command] = &[$(&$id),*];
        const NAME_CAPACITY: usize = {
            let mut width = 0;
            $(if $first.len() > width { width = $first.len(); }
                $(if $alias.len() > width { width = $alias.len(); })*
            )*
            width
        };

        fn lookup(uppercase: &str) -> Option<&'static Command> {
            match uppercase {
                $($first $(| $alias)* => Some(&$id),)*
                _ => None,
            }
        }
    };
}

commands! {
    ATTRIB: Companion "ATTRIB" => attrib::run => decoded, 0, 1, "help/attrib.txt", anywhere;
    BREAK: Builtin "BREAK" => super::break_command::run => raw, 1, 1, "help/break.txt";
    CALL: Builtin "CALL" => Shell::call => raw, 1, 1, "help/call.txt";
    CD: Builtin "CD" | "CHDIR" => cd_pushd_popd::cd => raw, 1, 1, "help/cd.txt";
    CHCP: Companion "CHCP" => chcp::run => words, 0, 1, "help/chcp.txt";
    CHOICE: Companion "CHOICE" => choice::run => decoded, 0, 0, "help/choice.txt";
    CLS: Builtin "CLS" => cls::run => raw, 1, 1, "help/cls.txt";
    COLOR: Builtin "COLOR" => super::color::run => raw, 1, 1, "help/color.txt";
    COMP: Companion "COMP" => comp::run => grouped(comp), 2, 1, "help/comp.txt", anywhere;
    COPY: Builtin "COPY" => copy::run => raw, 1, 1, "help/copy.txt";
    DATE: Builtin "DATE" => super::date_time::date => raw, 1, 1, "help/date.txt";
    DEL: Builtin "DEL" | "ERASE" => del::run => grouped(del), 1, 1, "help/del.txt";
    DIR: Builtin "DIR" => dir::run => words, 1, 1, "help/dir.txt";
    DOSKEY: Companion "DOSKEY" => super::doskey::run => raw, 0, 1, "help/doskey.txt";
    ECHO: Builtin "ECHO" => echo::run => raw, 1, 1, "help/echo.txt";
    ENDLOCAL: Builtin "ENDLOCAL" => setlocal_endlocal::endlocal => raw, 1, 1, "help/endlocal.txt";
    EXIT: Builtin "EXIT" => exit::run => decoded, 1, 1, "help/exit.txt";
    FC: Companion "FC" => fc::run => decoded, -1, 1, "help/fc.txt";
    FIND: Companion "FIND" => find::run => words, 0, 1, "help/find.txt";
    FINDSTR: Companion "FINDSTR" => findstr::run => words, 0, 1, "help/findstr.txt";
    FOR: Builtin "FOR" => unprepared_for => raw, 0, 1, "help/for.txt";
    FORFILES: Companion "FORFILES" => forfiles::run => decoded, 0, 0, "help/forfiles.txt";
    GOTO: Builtin "GOTO" => goto::run => raw, 1, 1, "help/goto.txt";
    HELP: Builtin "HELP" => show_help => raw, 1, 1, "help/help.txt";
    IF: Builtin "IF" => unprepared_if => raw, 0, 1, "help/if.txt";
    MD: Builtin "MD" | "MKDIR" => md::run => decoded, 1, 1, "help/md.txt";
    MKLINK: Builtin "MKLINK" => mklink::run => decoded, 1, 1, "help/mklink.txt", anywhere;
    MORE: Companion "MORE" => more::run => grouped(more), 0, 1, "help/more.txt";
    MOVE: Builtin "MOVE" => move_and_rename::move_files => named_decoded, 1, 1, "help/move.txt";
    PATH: Builtin "PATH" => super::path::run => raw, 1, 1, "help/path.txt";
    PAUSE: Builtin "PAUSE" => pause::run => raw, 1, 1, "help/pause.txt";
    POPD: Builtin "POPD" => cd_pushd_popd::popd => raw, 1, 1, "help/popd.txt";
    PROMPT: Builtin "PROMPT" => prompt::run => raw, 1, 1, "help/prompt.txt";
    PUSHD: Builtin "PUSHD" => cd_pushd_popd::pushd => raw, 1, 1, "help/pushd.txt";
    RD: Builtin "RD" | "RMDIR" => rd::run => rd, 1, 1, "help/rd.txt";
    REM: Builtin "REM" => rem::run => raw, 0, 1, "help/rem.txt";
    REN: Builtin "REN" | "RENAME" => move_and_rename::rename_files => named_decoded, 1, 1, "help/ren.txt";
    REPLACE: Companion "REPLACE" => super::replace::run => grouped(replace), 0, 1, "help/replace.txt";
    ROBOCOPY: Companion "ROBOCOPY" => robocopy::run => decoded, 16, 1, "help/robocopy.txt";
    SET: Builtin "SET" => set::run => raw, 1, 1, "help/set.txt";
    SETLOCAL: Builtin "SETLOCAL" => setlocal_endlocal::setlocal => decoded, 1, 1, "help/setlocal.txt";
    SHIFT: Builtin "SHIFT" => Shell::shift => raw_no_streams, 1, 1, "help/shift.txt";
    SORT: Companion "SORT" => sort::run => decoded, 0, 1, "help/sort.txt";
    START: Builtin "START" => start::run => raw, 1, 1, "help/start.txt";
    SUBST: Companion "SUBST" => super::subst::run => decoded, 0, 1, "help/subst.txt";
    TIME: Builtin "TIME" => super::date_time::time => raw, 1, 1, "help/time.txt";
    TIMEOUT: Companion "TIMEOUT" => timeout::run => decoded, 0, 0, "help/timeout.txt";
    TITLE: Builtin "TITLE" => super::title::run => raw, 1, 1, "help/title.txt";
    TREE: Companion "TREE" => tree::run => decoded, 0, 1, "help/tree.txt";
    TYPE: Builtin "TYPE" => type_command::run => decoded, 1, 1, "help/type.txt";
    VER: Builtin "VER" => ver::run => raw, 1, 1, "help/ver.txt";
    VERIFY: Builtin "VERIFY" => super::verify::run => raw, 1, 1, "help/verify.txt";
    WHERE: Companion "WHERE" => where_command::run => decoded, 0, 0, "help/where.txt";
    XCOPY: Companion "XCOPY" => xcopy::run => words, 0, 1, "help/xcopy.txt";
}

fn uppercase<'a>(name: &str, buffer: &'a mut [u8]) -> Option<&'a str> {
    let target = buffer.get_mut(..name.len())?;
    if !name.is_ascii() {
        return None;
    }
    target.copy_from_slice(name.as_bytes());
    target.make_ascii_uppercase();
    std::str::from_utf8(target).ok()
}

fn invoke(
    entry: &Command,
    name: &str,
    shell: &mut Shell,
    argument_tail: ArgumentTail<'_>,
    streams: &mut Streams,
) -> ExecutionResult {
    let text = argument_tail.source().trim();
    let help = text == "/?"
        || text.contains("/?")
            && argument_tail
                .words()
                .any(|word| compact::help(name, word.source()))
        || entry.kind == Kind::Companion && text == "\"/?\""
        || entry.help_anywhere
            && text.contains('?')
            && argument_tail.words().any(|word| word.decode() == "/?");
    if help {
        write_help(entry, streams)?;
        // Builtin /? preserves batch ERRORLEVEL except for HELP itself.
        if entry.kind == Kind::Builtin && !std::ptr::eq(entry, &HELP) {
            shell.set_command_status(entry.usage_status);
            return Ok(crate::shell::ControlFlow::Continue);
        }
        return shell.complete_with_status(entry.usage_status);
    }
    (entry.run)(shell, name, argument_tail, streams)
}

fn write_help(entry: &Command, streams: &mut Streams) -> io::Result<()> {
    for line in entry.help.lines() {
        streams.write_stdout_line(line)?;
    }
    Ok(())
}

fn unprepared_if(_: &mut Shell, _: &str, _: &mut Streams) -> ExecutionResult {
    Err(io::Error::other("Unsupported command: IF"))
}

fn unprepared_for(_: &mut Shell, _: &str, _: &mut Streams) -> ExecutionResult {
    Err(io::Error::other("Unsupported command: FOR"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn each_command_name_resolves_to_its_descriptor() {
        let mut seen = BTreeSet::new();
        for entry in ALL {
            for &name in entry.names {
                assert!(seen.insert(name), "Duplicate command name {name}");
                assert!(
                    std::ptr::eq(lookup(name).unwrap(), *entry),
                    "Unreachable handler for {name}"
                );
                assert!(is_shell_command(&name.to_ascii_lowercase()));
            }
        }
    }
}
