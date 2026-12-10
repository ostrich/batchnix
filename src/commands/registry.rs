//! Command inventory, dispatch, and help. Parser-owned statements dispatch separately.

use std::io;

use super::{
    attrib, cd_pushd_popd, chcp, choice, cls, comp, copy, del, dir, echo, exit, fc, find, findstr,
    forfiles, goto, md, mklink, more, move_and_rename, pause, prompt, rd, rem, robocopy, set,
    setlocal_endlocal, sort, start, timeout, tree, type_command, ver, where_command, xcopy,
};
use crate::io::{OutputEncoding, Streams};
use crate::shell::{ExecutionResult, Shell};
use crate::syntax;

pub(crate) fn is_shell_command(name: &str) -> bool {
    uppercase(name, &mut [0; NAME_CAPACITY])
        .and_then(lookup)
        .is_some()
}

pub(crate) fn builtin(
    shell: &mut Shell,
    name: &str,
    argument_tail: &str,
    source: &str,
    streams: &mut Streams,
) -> Option<ExecutionResult> {
    // ECHO punctuation is decided from the original (late-expanded) command.
    let source = source.trim_start();
    if source
        .get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("echo"))
        && let Some(suffix) = source.get(4..)
        && suffix.starts_with(['.', ':', '/', '('])
    {
        if suffix.trim_end() == "/?" {
            return Some(invoke(&ECHO, "ECHO", shell, "/?", streams));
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
    argument_tail: &str,
    streams: &mut Streams,
) -> Option<ExecutionResult> {
    let mut buffer = [0; NAME_CAPACITY + ".EXE".len()];
    let name = uppercase(name, &mut buffer)?;
    let name = if name == "CHCP.COM" {
        "CHCP"
    } else {
        name.strip_suffix(".EXE").unwrap_or(name)
    };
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

type Handler = fn(&mut Shell, &str, &str, &mut Streams) -> ExecutionResult;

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
    ($handler:path) => {
        |shell, _, argument_tail, streams| $handler(shell, argument_tail, streams)
    };
    ($handler:path, named) => {
        $handler
    };
    ($handler:path, no_streams) => {
        |shell, _, argument_tail, _| $handler(shell, argument_tail)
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
       $handler:path $(=> $named:ident)?, $usage_status:expr, $help_status:expr, $help:literal $(, $help_position:ident)?;)*) => {
        $(static $id: Command = Command {
            kind: Kind::$kind,
            names: &[$first, $($alias),*],
            run: handler!($handler $(, $named)?),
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
    ATTRIB: Companion "ATTRIB" => attrib::run, 0, 1, "help/attrib.txt", anywhere;
    CALL: Builtin "CALL" => Shell::call, 1, 1, "help/call.txt";
    CD: Builtin "CD" | "CHDIR" => cd_pushd_popd::cd, 1, 1, "help/cd.txt";
    CHCP: Companion "CHCP" => chcp::run, 0, 1, "help/chcp.txt";
    CHOICE: Companion "CHOICE" => choice::run, 0, 0, "help/choice.txt";
    CLS: Builtin "CLS" => cls::run, 1, 1, "help/cls.txt";
    COMP: Companion "COMP" => comp::run, 2, 1, "help/comp.txt", anywhere;
    COPY: Builtin "COPY" => copy::run, 1, 1, "help/copy.txt";
    DEL: Builtin "DEL" | "ERASE" => del::run, 1, 1, "help/del.txt";
    DIR: Builtin "DIR" => dir::run, 1, 1, "help/dir.txt";
    ECHO: Builtin "ECHO" => echo::run, 1, 1, "help/echo.txt";
    ENDLOCAL: Builtin "ENDLOCAL" => setlocal_endlocal::endlocal, 1, 1, "help/endlocal.txt";
    EXIT: Builtin "EXIT" => exit::run, 1, 1, "help/exit.txt";
    FC: Companion "FC" => fc::run, -1, 1, "help/fc.txt";
    FIND: Companion "FIND" => find::run, 0, 1, "help/find.txt";
    FINDSTR: Companion "FINDSTR" => findstr::run, 0, 1, "help/findstr.txt";
    FOR: Builtin "FOR" => unprepared_for, 0, 1, "help/for.txt";
    FORFILES: Companion "FORFILES" => forfiles::run, 0, 0, "help/forfiles.txt";
    GOTO: Builtin "GOTO" => goto::run, 1, 1, "help/goto.txt";
    HELP: Builtin "HELP" => show_help, 1, 1, "help/help.txt";
    IF: Builtin "IF" => unprepared_if, 0, 1, "help/if.txt";
    MD: Builtin "MD" | "MKDIR" => md::run, 1, 1, "help/md.txt";
    MKLINK: Builtin "MKLINK" => mklink::run, 1, 1, "help/mklink.txt", anywhere;
    MORE: Companion "MORE" => more::run, 0, 1, "help/more.txt";
    MOVE: Builtin "MOVE" => move_and_rename::move_files => named, 1, 1, "help/move.txt";
    PAUSE: Builtin "PAUSE" => pause::run, 1, 1, "help/pause.txt";
    POPD: Builtin "POPD" => cd_pushd_popd::popd, 1, 1, "help/popd.txt";
    PROMPT: Builtin "PROMPT" => prompt::run, 1, 1, "help/prompt.txt";
    PUSHD: Builtin "PUSHD" => cd_pushd_popd::pushd, 1, 1, "help/pushd.txt";
    RD: Builtin "RD" | "RMDIR" => rd::run => named, 1, 1, "help/rd.txt";
    REM: Builtin "REM" => rem::run, 0, 1, "help/rem.txt";
    REN: Builtin "REN" | "RENAME" => move_and_rename::rename_files => named, 1, 1, "help/ren.txt";
    SET: Builtin "SET" => set::run, 1, 1, "help/set.txt";
    SETLOCAL: Builtin "SETLOCAL" => setlocal_endlocal::setlocal, 1, 1, "help/setlocal.txt";
    SHIFT: Builtin "SHIFT" => Shell::shift => no_streams, 1, 1, "help/shift.txt";
    SORT: Companion "SORT" => sort::run, 0, 1, "help/sort.txt";
    START: Builtin "START" => start::run, 1, 1, "help/start.txt";
    TIMEOUT: Companion "TIMEOUT" => timeout::run, 0, 0, "help/timeout.txt";
    TREE: Companion "TREE" => tree::run, 0, 1, "help/tree.txt";
    TYPE: Builtin "TYPE" => type_command::run, 1, 1, "help/type.txt";
    VER: Builtin "VER" => ver::run, 1, 1, "help/ver.txt";
    WHERE: Companion "WHERE" => where_command::run, 0, 0, "help/where.txt";
    ROBOCOPY: Companion "ROBOCOPY" => robocopy::run, 16, 1, "help/robocopy.txt";
    XCOPY: Companion "XCOPY" => xcopy::run, 0, 1, "help/xcopy.txt";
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
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let help = argument_tail.trim() == "/?"
        || entry.kind == Kind::Companion && argument_tail.trim() == "\"/?\""
        || entry.help_anywhere
            && syntax::decode_argument_words(argument_tail)
                .into_iter()
                .any(|arg| arg == "/?");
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
