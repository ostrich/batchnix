//! Scripted sessions exercise the same stop and resume loop as a human at the prompt.

use super::support::Fixture;
use std::fs;

fn session(script: &str, commands: &str) -> (String, String) {
    let root = Fixture::new();
    root.write("probe.cmd", script);
    root.write("commands", commands);
    let debug = root.run(&["--debug-commands", "commands", "probe.cmd"]);
    let log = String::from_utf8(debug.stderr).unwrap();
    assert_eq!(debug.status.code(), Some(0), "{log}");
    assert!(!log.contains("Error:"), "{log}");
    (
        String::from_utf8(debug.stdout)
            .unwrap()
            .replace("\r\n", "\n"),
        log,
    )
}

#[test]
fn pauses_preserve_percent_timing_and_track_loop_bindings() {
    let script = concat!(
        "@echo off\r\nsetlocal enabledelayedexpansion\r\nset x=before\r\n",
        "if defined x (\r\n  set x=after\r\n  echo %x% !x!\r\n",
        "  for %%i in (1 2) do (\r\n    echo %%i\r\n    call :sub %%i\r\n  )\r\n)\r\n",
        "echo done\r\nexit /b 0\r\n:sub\r\necho %1\r\nexit /b 0\r\n"
    );
    let (out, log) = session(
        script,
        "b 5\nc\nwatch x\nn\nn\nexpand\nb 9 if %%i EQU 2\nc\nlocals\ns\nbt\nargs\nfinish\nc\n",
    );
    assert_eq!(out, "before after\n1\n1\n2\n2\ndone\n");
    for fragment in [
        "probe.cmd:5:3",
        r#"x = "before" -> "after""#,
        "probe.cmd:6:3",
        "Percent  echo before !x!",
        "%%i=2",
        "probe.cmd:15:1",
        "#1 ",
        "%1=2",
        "probe.cmd:12:1",
    ] {
        assert!(log.contains(fragment), "{fragment}\n{log}");
    }
}

#[test]
fn maps_continuations_and_generated_separators() {
    let (_, log) = session(
        "@echo off\r\nset \"cmd=echo first & echo second\"\r\n%cmd% & ^\r\n  echo last\r\n",
        "s\ns\ns\ns\nc\n",
    );
    assert_eq!(log.matches("probe.cmd:3:1 ").count(), 2, "{log}");
    assert!(log.contains("probe.cmd:4:3"), "{log}");
}

#[cfg(unix)]
#[test]
fn breakpoints_follow_symlinks_without_matching_unrelated_scripts() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("lib")).unwrap();
    std::os::unix::fs::symlink("lib", root.0.join("alias")).unwrap();
    root.write(
        "parent.cmd",
        "@echo off\ncall child.cmd\ncall lib/child.cmd\ncall lib/child.cmd\n",
    );
    root.write("child.cmd", "@echo off\necho other\n");
    root.write("lib/child.cmd", "@echo off\necho selected\n");
    let alias = root.0.join("alias/child.cmd");
    let physical = alias.canonicalize().unwrap();
    // Clear through the other spelling before the second visit.
    root.write(
        "steps",
        &format!(
            "break {}:2\nc\nclear {}:2\nc\n",
            alias.display(),
            physical.display()
        ),
    );

    let output = root.run(&["--debug-commands", "steps", "parent.cmd"]);
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    assert_eq!(output.stdout, b"other\nselected\nselected\n");
    assert_eq!(log.matches("Breakpoint 1 in ").count(), 1, "{log}");
    assert!(log.contains("lib/child.cmd:2:1"), "{log}");
    assert!(
        log.contains(&format!("Breakpoint 1 at {}:2", alias.display())),
        "{log}"
    );
}

#[test]
fn debugger_commands_preserve_script_stdin_and_scope_journals() {
    let root = Fixture::new();
    root.write(
        "probe.cmd",
        "@echo off\nset x=outer\nsetlocal\nset /p input=\necho %input% %x%\nendlocal\necho %x%\n",
    );
    root.write(
        "cmds",
        "b 4\nc\nexec set x=copy\np x\nexec! set x=live\nexec! exit /b 7\np x\nc\n",
    );
    let debug = root.run_with_input(&["--debug-commands", "cmds", "probe.cmd"], b"read\r\n");
    let log = String::from_utf8(debug.stderr).unwrap();
    assert!(
        log.contains("x = outer") && log.contains("x = live"),
        "{log}"
    );
    assert_eq!(
        String::from_utf8(debug.stdout)
            .unwrap()
            .replace("\r\n", "\n"),
        "read live\nouter\n"
    );
}

#[test]
fn skipped_operations_never_stop_or_open_files_and_quit_precedes_redirects() {
    let root = Fixture::new();
    root.write(
        "probe.cmd",
        "@echo off\necho ok || echo skipped >skip\necho replacement >existing\n",
    );
    root.write("existing", "original");
    root.write("cmds", "break 2:12\nbreak 3\nc\nq\n");
    let debug = root.run(&["--debug-commands", "cmds", "probe.cmd"]);
    let log = String::from_utf8(debug.stderr).unwrap();
    assert_eq!(debug.status.code(), Some(130), "{log}");
    assert!(log.contains("Breakpoint 2 in"), "{log}");
    assert!(!root.0.join("skip").exists());
    assert_eq!(fs::read(root.0.join("existing")).unwrap(), b"original");
}

#[test]
fn steps_pipeline_restarts_and_capture_workers_without_losing_output() {
    let (out, log) = session(
        "@echo off\n(\n  echo pipeline\n) | find \"pipeline\"\nfor /f %%i in ('echo captured') do echo %%i\n",
        "s\nb command echo\nc\nthreads\nc\nc\nc\n",
    );
    assert_eq!(out, "pipeline \ncaptured\n");
    assert!(
        log.contains("pipeline 1")
            && log.contains("probe.cmd:3:3")
            && log.contains("<command>:1:1"),
        "{log}"
    );
}

#[test]
fn slash_c_and_inline_commands_use_individual_columns() {
    let root = Fixture::new();
    root.write("steps", "s\nc\n");
    let output = root.run(&["--debug-commands", "steps", "/c", "echo one & echo two"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("<command>:1:12"));
}

#[test]
fn command_breakpoints_see_dynamic_names_before_redirects() {
    let root = Fixture::new();
    root.write(
        "probe.cmd",
        "@echo off\nsetlocal enabledelayedexpansion\nset op=echo\n!op! dynamic>existing\n",
    );
    root.write("existing", "original");
    root.write("cmds", "n\nb command echo\nc\nexpand\nq\n");
    let debug = root.run(&["--debug-commands", "cmds", "probe.cmd"]);
    let log = String::from_utf8_lossy(&debug.stderr);
    assert!(log.contains("Ready    echo dynamic"), "{log}");
    assert_eq!(fs::read(root.0.join("existing")).unwrap(), b"original");
}

#[test]
fn watchpoint_keeps_the_command_that_changed_the_value() {
    let (out, log) = session(
        concat!(
            "@echo off\nsetlocal EnableDelayedExpansion\nset value=old\n",
            "call :change\necho !value!\nexit /b 0\n",
            ":change\nset value=!value!-new\nexit /b\n"
        ),
        "tbreak 4\nc\nwatch value\ns\nexpand\nc\nexpand\nset value=edited\nexpand\nc\n",
    );
    assert_eq!(out, "edited\n");
    let (before, after) = log.split_once("Watchpoint 2  value =").unwrap();
    assert!(before.contains("Delayed  pending"), "{log}");
    assert!(!before.contains("Ready"), "{log}");
    assert!(!after.contains("Delayed  pending"), "{log}");
    assert_eq!(
        after.matches("Ready    set value=old-new").count(),
        2,
        "{log}"
    );
}

#[test]
fn nested_scope_return_triggers_watch_and_temporary_label_only_once() {
    let (output, log) = session(
        "@echo off\nset x=initial\ncall :foo\ncall :foo\necho %x%\nexit /b 0\n:foo\nsetlocal\nset x=changed\nexit /b 0\n",
        "tbreak :foo\nc\nwatch x\nc\nc\nunwatch x\nc\n",
    );
    assert_eq!(output, "initial\n");
    assert_eq!(log.matches("Breakpoint 1 in").count(), 1, "{log}");
    assert!(log.contains(r#""changed" -> "initial""#), "{log}");
}

#[test]
fn logpoints_and_conditions_treat_metacharacters_as_data() {
    let root = Fixture::new();
    root.write(
        "probe.cmd",
        "@echo off\nset \"x=a & echo bad>unexpected\"\nfor %%i in (1 2 3) do (\n echo %%i\n)\n",
    );
    root.write(
        "cmds",
        "log 4 value={x} i={%%i}\nb 4 if defined x\nignore 2 2\nc\np %%i\nc\n",
    );
    let out = root.run(&["--debug-commands", "cmds", "probe.cmd"]);
    let log = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");
    assert_eq!(
        log.matches("value=a & echo bad>unexpected i=").count(),
        3,
        "{log}"
    );
    assert!(log.contains("%%i = 3"), "{log}");
    assert!(!root.0.join("unexpected").exists());
}

#[test]
fn inspecting_ansi_text_never_sends_controls_to_the_debugger_console() {
    let root = Fixture::new();
    root.write(
        "probe.cmd",
        "@echo off\r\nset \"wipe=\x1b[2J\x1b[H\"\r\necho %wipe%board\r\n",
    );
    root.write(
        "steps",
        concat!(
            "b 3\nlog 3 value={wipe}\ndisplay wipe\nc\n",
            "expand\np wipe\nenv wipe\nexec echo %wipe%preview\n",
            "b command echo\nc\nexpand\nc\n"
        ),
    );
    let output = root.run(&["--debug-commands", "steps", "probe.cmd"]);
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log:?}");
    assert!(!log.contains('\x1b'), "{log:?}");
    for line in [
        r#"set "wipe=\x1b[2J\x1b[H""#,
        r"value=\x1b[2J\x1b[H",
        r"wipe = \x1b[2J\x1b[H",
        r"wipe=\x1b[2J\x1b[H",
        r"Percent  echo \x1b[2J\x1b[Hboard",
        r"Ready    echo \x1b[2J\x1b[Hboard",
        r"\x1b[2J\x1b[Hpreview",
    ] {
        assert!(log.contains(line), "Missing {line} in {log}");
    }
    // The script still owns its actual stdout, including its screen controls.
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n"),
        "\x1b[2J\x1b[Hboard\n"
    );
}
