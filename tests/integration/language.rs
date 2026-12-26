use super::support::*;
use std::fs;

#[test]
fn streamed_for_inputs_keep_file_boundaries_and_capture_redirection() {
    let root = Fixture::new();
    root.write("one.txt", "heading one\r\na\r\n");
    root.write("two.txt", "heading two\r\nb\r\n");
    root.write(
        "probe.cmd",
        concat!(
            "@echo off\r\n",
            "for /f \"skip=1\" %%i in (one.txt two.txt) do echo [%%i]\r\n",
            "(for /f %%i in ('echo diagnostic 1^>^&2 ^& echo result') do echo [%%i]) 2>err.txt\r\n",
            "for /f %%i in (one.txt missing.txt) do goto done\r\n",
            ":done\r\n",
            "echo finished\r\n",
        ),
    );
    expect(
        &root.run(&["probe.cmd"]),
        0,
        "[a]\n[b]\n[result]\nfinished\n",
    );
    assert_eq!(
        fs::read(root.0.join("err.txt")).unwrap(),
        b"diagnostic  \r\n"
    );
}

#[test]
fn scope_changes_restore_removals_and_isolate_child_writes() {
    let root = Fixture::new();
    root.write(
        "probe.cmd",
        concat!(
            "@echo off\r\n",
            "set BATCHNIX_SCOPE=outer\r\n",
            "set BATCHNIX_REMOVED=present\r\n",
            "setlocal\r\n",
            "set BATCHNIX_SCOPE=inner\r\n",
            "set BATCHNIX_REMOVED=\r\n",
            "setlocal\r\n",
            "set BATCHNIX_SCOPE=nested\r\n",
            "endlocal\r\n",
            "cmd /c set BATCHNIX_SCOPE=child\r\n",
            "echo [%BATCHNIX_SCOPE%][%BATCHNIX_REMOVED%]\r\n",
            "endlocal\r\n",
            "echo [%BATCHNIX_SCOPE%][%BATCHNIX_REMOVED%]\r\n",
        ),
    );
    expect(
        &root.run(&["probe.cmd"]),
        0,
        "[inner][]\n[outer][present]\n",
    );
}

#[test]
fn rem_ends_at_the_physical_line_in_batch_statements() {
    let root = Fixture::new();
    root.write(
        "comments.cmd",
        concat!(
            "@echo off\r\n",
            "rem ( & echo hidden\r\n",
            "@REM ) | echo hidden\r\n",
            "rem unclosed \" ^\r\n",
            "echo top-level\r\n",
            "echo chain& rem ^\r\n",
            "(\r\n",
            "  rem closing ) & echo hidden\r\n",
            "  rem opening ( ^\r\n",
            "  echo group\r\n",
            ")\r\n",
            "if 1==1 rem (\r\n",
            "for %%i in (rem value) do echo %%i\r\n",
            "if 1==1 for %%i in (rem nested) do echo %%i\r\n",
            "for %%i in (one) do rem (\r\n",
            "echo done\r\n",
        ),
    );
    expect(
        &root.run(&["comments.cmd"]),
        0,
        "top-level\nchain\ngroup\nrem\nvalue\nrem\nnested\ndone\n",
    );
}

#[test]
fn call_reparse_and_multiline_prompt_input() {
    let root = Fixture::new();
    root.write(
        "call.cmd",
        "@echo off\nset value=nested\ncall echo %%value%%\nexit /b 0\n",
    );
    expect(&root.run(&["call.cmd"]), 0, "nested\n");
    let input = b"(\necho(hello\necho world\n)\nexit /b 6\n";
    expect(&root.run_with_input(&[], input), 6, "hello\nworld\n");
}

#[test]
fn pipeline_exceeds_pipe_buffer_and_stops_on_closed_reader() {
    let root = Fixture::new();
    let input = "hello world\n".repeat(40_000);
    root.write("large.txt", &input);
    expect(
        &root.run(&["/C", "type large.txt|find /c hello"]),
        0,
        "40000\n",
    );
    expect(
        &root.run(&["/C", "type large.txt|echo finished"]),
        0,
        "finished\n",
    );
}

#[test]
fn dynamic_time_can_be_shadowed_and_tracks_command_extensions() {
    let root = Fixture::new();
    root.write(
        "clock.cmd",
        "@echo off\nset \"TIME=\"\necho live=[%TIME%]\nset \"TiMe=pinned\"\necho override=[%TIME%] delayed=[!TIME!]\nset \"TIME=\"\nsetlocal disableextensions\necho disabled=[%TIME%]\nendlocal\nexit /b 0\n",
    );
    let output = root.run(&["/V:ON", "clock.cmd"]);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = text(&output.stdout);
    let mut lines = stdout.lines();
    let stamp = lines
        .next()
        .and_then(|line| line.strip_prefix("live=["))
        .and_then(|line| line.strip_suffix(']'))
        .expect("TIME should be printed");
    assert!(
        matches!(
            stamp.as_bytes(),
            [
                b' ' | b'1' | b'2',
                b'0'..=b'9',
                b':',
                b'0'..=b'5',
                b'0'..=b'9',
                b':',
                b'0'..=b'5',
                b'0'..=b'9',
                b'.',
                b'0'..=b'9',
                b'0'..=b'9',
            ]
        ) && &stamp[..2] <= "23",
        "{stamp:?}"
    );
    assert_eq!(lines.next(), Some("override=[pinned] delayed=[pinned]"));
    assert_eq!(lines.next(), Some("disabled=[]"));
    assert_eq!(lines.next(), None);
}

#[test]
fn batch_status_and_call_condition_keep_errorlevel_separate() {
    let root = Fixture::new();
    root.write(
        "child.bat",
        include_str!("../conformance/scripts/status.bat"),
    );
    expect(&root.run(&["child.bat"]), 0, "quit=[7]\n");
    expect(
        &root.run(&[
            "/V:ON",
            "/C",
            "call child.bat && echo unexpected||echo expected&echo level=[!ERRORLEVEL!]",
        ]),
        0,
        "quit=[7]\nexpected\nlevel=[7]\n",
    );
    expect(
        &root.run(&["/C", "choice /c ABC /t 0 /d C >nul&exit /b"]),
        3,
        "",
    );
}

#[test]
fn dynamic_date_and_command_line_follow_extension_and_environment_rules() {
    let root = Fixture::new();
    root.write("child.cmd", "@echo [%CMDCMDLINE%]\n");
    root.write(
        "dynamic.cmd",
        concat!(
            "@echo off\n",
            "set \"DATE=\"\n",
            "set \"CMDCMDLINE=\"\n",
            "echo %DATE%\n",
            "echo [%CMDCMDLINE%]\n",
            "cmd /q /c child.cmd\n",
            "set \"DATE=override\"\n",
            "setlocal disableextensions\n",
            "echo [%DATE%][%CMDCMDLINE%]\n",
            "exit /b 0\n",
        ),
    );
    let output = root.run(&["/V:ON", "dynamic.cmd"]);
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    let stdout = text(&output.stdout);
    let mut lines = stdout.lines();
    let date = lines.next().unwrap();
    assert!(
        jiff::civil::Date::strptime("%a %m/%d/%Y", date).is_ok(),
        "{date:?}"
    );
    let invocation = lines.next().unwrap();
    assert!(
        invocation.contains("batchnix") && invocation.ends_with("dynamic.cmd]"),
        "{invocation:?}"
    );
    assert_eq!(lines.next(), Some("[cmd /q /c child.cmd]"));
    assert_eq!(lines.next(), Some("[override][]"));
    assert_eq!(lines.next(), None);
}

#[test]
fn file_modifiers_combine_metadata_in_stock_order() {
    let root = Fixture::new();
    root.write("Long File Name.txt", "test");
    root.write(
        "metadata.cmd",
        concat!(
            "@echo off\n",
            "for %%I in (\"Long File Name.txt\" missing) do (\n",
            "  echo [%%~aI][%%~tI][%%~zI][%%~sI]\n",
            "  echo [%%~nxztaI]\n",
            ")\n",
        ),
    );
    let output = root.run(&["metadata.cmd"]);
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    let stdout = text(&output.stdout);
    let mut lines = stdout.lines();
    let line = lines.next().unwrap();
    let fields: Vec<_> = line
        .strip_prefix('[')
        .unwrap()
        .strip_suffix(']')
        .unwrap()
        .split("][")
        .collect();
    assert_eq!(fields.len(), 4);
    assert_eq!(fields[0].len(), 11);
    assert!(
        jiff::civil::DateTime::strptime("%m/%d/%Y %I:%M %p", fields[1]).is_ok(),
        "{fields:?}"
    );
    assert_eq!(fields[2], "4");
    assert!(std::path::Path::new(fields[3]).is_file(), "{fields:?}");
    assert_eq!(
        lines.next(),
        Some(format!("[{} {} 4 Long File Name.txt]", fields[0], fields[1]).as_str())
    );
    assert!(lines.next().unwrap().starts_with("[][][]["));
    assert_eq!(lines.next(), Some("[missing]"));
    assert_eq!(lines.next(), None);
}

#[test]
fn for_f_decodes_utf8_and_legacy_oem_files() {
    let root = Fixture::new();
    fs::write(root.0.join("oem.txt"), b"caf\x82\r\n").unwrap();
    root.write("utf8.txt", "café\n");
    root.write(
        "read.cmd",
        "@echo off\nfor /f \"delims=\" %%I in (oem.txt utf8.txt) do echo %%I\n",
    );
    expect(&root.run(&["read.cmd"]), 0, "café\ncafé\n");
}

#[test]
fn path_verify_and_clock_commands() {
    let root = super::support::Fixture::new();
    root.write("check.cmd", "@echo off\r\npath=before\r\nsetlocal\r\npath after\r\npath\r\nendlocal\r\npath\r\nverify on\r\nverify\r\nverify other 2>nul\r\necho %errorlevel%\r\n");
    let result = root.run(&["check.cmd"]);
    assert_eq!(
        super::support::text(&result.stdout),
        "PATH=after\nPATH=before\nVERIFY is on.\n1\n"
    );
    for (line, marker) in [("date /t", "/"), ("time /t", ":")] {
        let result = root.run(&["/c", line]);
        assert!(result.status.success() && super::support::text(&result.stdout).contains(marker));
    }
}

#[test]
fn file_time_modifier_uses_local_time_across_a_dst_gap() {
    use std::time::{Duration, SystemTime};

    let root = Fixture::new();
    root.write(
        "probe.cmd",
        "@echo off\nfor %%i in (before after) do echo %%~ti\n",
    );
    // March 10, 2024 at 07:00 UTC is the US Eastern spring transition.
    for (file, seconds) in [("before", 1_710_053_999), ("after", 1_710_054_000)] {
        fs::File::create(root.0.join(file))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }
    for (zone, expected) in [
        ("UTC", "03/10/2024 06:59 AM\n03/10/2024 07:00 AM\n"),
        (
            "EST5EDT,M3.2.0,M11.1.0",
            "03/10/2024 01:59 AM\n03/10/2024 03:00 AM\n",
        ),
        (
            "America/New_York",
            "03/10/2024 01:59 AM\n03/10/2024 03:00 AM\n",
        ),
    ] {
        if zone.contains('/') && jiff::tz::TimeZone::get(zone).is_err() {
            continue; // Minimal Unix systems may lack an installed zone database.
        }
        let result = std::process::Command::new(binary())
            .current_dir(&root.0)
            .env("TZ", zone)
            .arg("probe.cmd")
            .output()
            .unwrap();
        expect(&result, 0, expected);
    }
}

#[test]
fn trace_follows_frames_without_changing_script_streams_or_status() {
    let root = Fixture::new();
    root.write(
        "trace.cmd",
        concat!(
            "@echo off\r\n",
            "setlocal EnableDelayedExpansion\r\n",
            "set x=before\r\n",
            "if defined x (\r\n",
            "set x=after\r\n",
            "echo %x% !x!\r\n",
            ") 2>inside.txt\r\n",
            "call :work && echo wrong || echo failed\r\n",
            "exit /b 7\r\n",
            ":work\r\n",
            "exit /b 3\r\n"
        ),
    );
    let plain = root.run(&["trace.cmd"]);
    expect(&plain, 7, "before after\nfailed\n");
    let traced = root.run(&["--trace", "trace.cmd"]);
    assert_eq!(traced.status.code(), plain.status.code());
    assert_eq!(traced.stdout, plain.stdout);
    assert!(fs::read(root.0.join("inside.txt")).unwrap().is_empty());
    let events = String::from_utf8(traced.stderr).unwrap();
    for event in [
        "trace.cmd:4 source",
        "trace.cmd:4 expanded",
        "trace.cmd:4 if true",
        "trace.cmd:4 run \"echo before after\"",
        "trace.cmd:11 run \"exit /b 3\"",
        "trace.cmd:8 branch && skip",
        "trace.cmd:8 branch || run",
        "trace.cmd:9 status=7 errorlevel=7",
    ] {
        assert!(events.contains(event), "missing {event} in {events}");
    }
    assert!(!events.contains("run \"echo wrong"));
}
