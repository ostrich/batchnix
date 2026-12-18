use super::support::*;
use std::fs;

#[test]
fn startup_scripts_skip_redirected_sessions_and_noninteractive_commands() {
    let root = Fixture::new();
    root.write("settings.toml", "[interactive]\nstartup = 'init.cmd'\n");
    root.write("init.cmd", "@echo ran>started.txt\n");
    root.write("plain.cmd", "@exit /b 0\n");
    for args in [
        &["-c", "settings.toml"][..],
        &["-c", "settings.toml", "/K", "echo ready"],
        &["-c", "settings.toml", "/C", "echo ready"],
        &["-c", "settings.toml", "plain.cmd"],
    ] {
        let output = root.run_with_input(args, b"exit 0\r\n");
        assert!(output.status.success(), "{output:?}");
        assert!(!root.0.join("started.txt").exists(), "{args:?}");
    }
}

#[test]
fn short_startup_options_match_long_forms() {
    let root = Fixture::new();
    let help = root.run(&["--help"]);
    assert!(help.status.success());
    assert!(help.stderr.is_empty());
    assert!(text(&help.stdout).contains("-e, --encoding LABEL"));
    expect(&root.run(&["-h"]), 0, &text(&help.stdout));
    expect(&root.run(&["/Q", "-h"]), 0, &text(&help.stdout));

    let version = format!("batchnix {}\n", env!("CARGO_PKG_VERSION"));
    expect(&root.run(&["-v"]), 0, &version);
    expect(&root.run(&["/Q", "-v"]), 0, &version);

    fs::write(
        root.0.join("legacy.cmd"),
        b"@echo off\r\necho caf\xe9 %1\r\n",
    )
    .unwrap();
    expect(
        &root.run(&["-e", "windows-1252", "legacy.cmd", "-h"]),
        0,
        "café -h\n",
    );
}

#[test]
fn redirection_and_search_commands() {
    let root = Fixture::new();
    root.write("b.txt", "beta\n");
    root.write("a.txt", "alpha\n");
    let output = root.run(&["/C", "dir /b *.txt|findstr /l .txt|sort /r"]);
    expect(&output, 0, "b.txt\na.txt\n");
    let output = root.run(&[
        "/C",
        "echo alpha>created.txt&echo beta>>created.txt&find /i /v ALPHA <created.txt",
    ]);
    expect(&output, 0, "beta\n");
    assert_eq!(
        text(&fs::read(root.0.join("created.txt")).unwrap()),
        "alpha\nbeta\n"
    );

    let output = root.run(&["/C", "missing_batchnix_program 2>&1 >nul"]);
    assert!(text(&output.stdout).contains("missing_batchnix_program"));
    assert!(output.stderr.is_empty());
    let output = root.run(&["/C", "missing_batchnix_program >nul 2>&1"]);
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

#[cfg(unix)]
#[test]
fn unix_drives_and_native_processes() {
    let root = Fixture::new();
    fs::create_dir_all(root.0.join("root/Folder")).unwrap();
    fs::create_dir(root.0.join("secondary")).unwrap();
    root.write("root/Folder/Foo.txt", "first\n");
    let first = format!("C={}", root.0.join("root").display());
    let second = format!("D={}", root.0.join("secondary").display());
    let args = [
        "--drive",
        &first,
        "-d",
        &second,
        "/C",
        r"C:&cd folder&cd D:\&type C:foo.txt&echo %COMSPEC%>nul&D:&C:&cd",
    ];
    expect(&root.run(&args), 0, "first\nC:\\Folder\n");

    #[cfg(target_os = "linux")]
    {
        root.write("root/Folder/FOO.txt", "second\n");
        let output = root.run(&["--drive", &first, "/C", r"type C:\folder\foo.txt"]);
        assert!(!output.status.success());
        assert!(text(&output.stderr).contains("Ambiguous mapped path component"));
    }

    expect(
        &root.run(&["/C", r#""/bin/echo" "two words""#]),
        0,
        "two words\n",
    );
    let output = root.run(&["/C", r#"/bin/echo "two words""#]);
    expect(&output, 0, "two words\n");
}

#[cfg(unix)]
#[test]
fn unix_child_environment_preserves_variable_spelling() {
    use std::os::unix::fs::PermissionsExt;

    let root = Fixture::new();
    root.write(
        "env-probe",
        "#!/bin/sh\nprintf '%s/%s/%s\\n' \"$BnChildProbe\" \"$bnchildprobe\" \"$BNCHILDPROBE\"\n",
    );
    fs::set_permissions(root.0.join("env-probe"), fs::Permissions::from_mode(0o700)).unwrap();
    root.write(
        "env.cmd",
        "@echo off\nset BnChildProbe=first\nset bnchildprobe=second\nsetlocal\nset BNCHILDPROBE=\nset bnchildprobe=inner\n./env-probe\nendlocal\n./env-probe\n",
    );
    expect(&root.run(&["env.cmd"]), 0, "/inner/\nsecond//\n");
}

#[test]
fn direct_script_arguments_preserve_native_argument_boundaries() {
    let root = Fixture::new();
    root.write("args.cmd", "@echo [%~1][%~2][\"%~3\"]\n");
    expect(
        &root.run(&["args.cmd", "/p:Audit=1,2", "x;y", "caret^value"]),
        0,
        "[/p:Audit=1,2][x;y][\"caret^value\"]\n",
    );
}

#[cfg(windows)]
#[test]
fn windows_native_command_line() {
    let root = Fixture::new();
    expect(
        &root.run(&[
            "/C",
            r#""%SystemRoot%\System32\cmd.exe" /D /C "echo native process""#,
        ]),
        0,
        "native process\n",
    );
}

#[test]
fn nested_cmd_keep_open_reads_its_redirected_input_and_returns_status() {
    let root = Fixture::new();
    root.write("commands.txt", "echo %BN_CHILD%\r\nexit 7\r\n");
    root.write(
        "outer.cmd",
        "@echo off\r\nset PROMPT=child$G\r\nset BN_CHILD=outer\r\ncmd /D /Q /K \"set BN_CHILD=inner\" <commands.txt\r\necho status=%ERRORLEVEL% value=%BN_CHILD%\r\n",
    );
    expect(
        &root.run(&["outer.cmd"]),
        0,
        "\nchild>inner\n\nchild>status=7 value=outer\n",
    );
}

#[test]
fn cmd_unicode_output_applies_to_redirected_shell_text_and_builtin_type() {
    let root = Fixture::new();
    fs::write(root.0.join("legacy.txt"), b"caf\x82\r\n\x1aignored").unwrap();
    root.write(
        "unicode.cmd",
        concat!(
            "@echo off\n",
            "echo café>echo.txt\n",
            "type legacy.txt>type.txt\n",
            "echo one|find /c \"one\"\n",
            "cmd /c echo child\n",
            "cmd /u /c echo unicode>child.txt\n",
            "echo diagnostic 1>&2\n",
        ),
    );
    let result = root.run(&["/U", "unicode.cmd"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(text(&result.stdout), "1\nchild\n");
    let utf16 = |value: &str| {
        value
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    };
    assert_eq!(result.stderr, utf16("diagnostic \r\n"));
    for (file, expected) in [
        ("echo.txt", "café\r\n"),
        ("type.txt", "café\r\n"),
        ("child.txt", "unicode\r\n"),
    ] {
        assert_eq!(
            fs::read(root.0.join(file)).unwrap(),
            utf16(expected),
            "{file}"
        );
    }
}

#[test]
fn cmd_last_output_encoding_switch_wins() {
    let root = Fixture::new();
    root.write("prompt.cmd", "@echo off\nset /p value=café:\n");
    let output = root.run_with_input(&["/U", "/A", "prompt.cmd"], b"yes\r\n");
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    assert_eq!(output.stdout, b"caf\x82:");
    let output = root.run_with_input(&["/A", "/U", "prompt.cmd"], b"yes\r\n");
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    assert_eq!(output.stdout, b"c\0a\0f\0\xe9\0:\0");
}

#[test]
fn cmd_s_removes_the_outer_quotes_and_preserves_trailing_text() {
    let root = Fixture::new();
    expect(
        &root.run(&["/S", "/C", r#""echo value" tail"#]),
        0,
        "value tail\n",
    );
    expect(
        &root.run(&["/S", "/C", r#"echo "value""#]),
        0,
        "\"value\"\n",
    );
    root.write("nested.cmd", "@echo off\ncmd /s /c \"echo value\" tail\n");
    expect(&root.run(&["nested.cmd"]), 0, "value tail\n");
}

#[cfg(unix)]
#[test]
fn chcp_controls_redirected_conversion_and_multibyte_boundaries() {
    let root = Fixture::new();
    root.write("convert.cmd","@echo off\r\nchcp 1252 >nul\r\nfor /f %%i in (input) do echo %%i\r\nchcp 65001 >nul\r\necho café\r\n");
    fs::write(root.0.join("input"), b"caf\xe9").unwrap();
    assert_eq!(
        root.run(&["/a", "convert.cmd"]).stdout,
        b"caf\xe9\r\ncaf\xc3\xa9\r\n"
    );
    let text = format!("{}😀!", "a".repeat(8191));
    root.write("split", &text);
    let result = root.run(&["/u", "/c", "chcp 65001 >nul & type split"]);
    assert_eq!(
        result.stdout,
        text.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    );
}

#[test]
fn substitutions_survive_popd_and_doskey_is_prompt_only() {
    let f = Fixture::new();
    fs::create_dir(f.0.join("data")).unwrap();
    f.write("data/item", "found\n");
    f.write("defs", "greet=echo hello\n");
    f.write(
        "test.cmd",
        r#"@echo off
pushd data
subst Q: .
popd
type Q:\item
subst Q: /D
doskey /macrofile=defs
doskey echo=echo changed
echo original
doskey echo=
doskey /macros
"#,
    );
    expect(
        &f.run(&["test.cmd"]),
        0,
        "found\noriginal\ngreet=echo hello\n",
    );
}

#[test]
fn replace_recurses_only_on_destination_and_adds_only_missing_files() {
    let f = Fixture::new();
    fs::create_dir_all(f.0.join("out/sub")).unwrap();
    f.write("a.txt", "new");
    f.write("b.txt", "extra");
    f.write("out/sub/a.txt", "old");
    expect(&f.run(&["/c", "replace *.txt out"]), 0, "");
    assert!(f.run(&["/c", "replace *.txt out /s"]).status.success());
    assert_eq!(fs::read(f.0.join("out/sub/a.txt")).unwrap(), b"new");
    assert!(!f.0.join("out/sub/b.txt").exists());
    f.write("out/a.txt", "keep");
    assert!(f.run(&["/c", "replace *.txt out /a"]).status.success());
    assert_eq!(fs::read(f.0.join("out/a.txt")).unwrap(), b"keep");
    assert_eq!(fs::read(f.0.join("out/b.txt")).unwrap(), b"extra");
    assert_eq!(
        f.run(&["/c", "replace *.txt out /a /s"]).status.code(),
        Some(11)
    );
}

#[test]
fn startup_color_and_completion_also_work_in_nested_cmd() {
    let f = Fixture::new();
    expect(
        &f.run(&["/T:0A", "/F:off", "/c", "cmd /f:on /t:1e /c echo ok"]),
        0,
        "ok\n",
    );
}

#[test]
fn compact_switches_preserve_the_remaining_command_line() {
    let root = Fixture::new();
    root.write("a.txt", "foo/bar\n");
    root.write("b.txt", "other\n");
    expect(
        &root.run(&["/d/q/c", "dir/b/o:n *.txt"]),
        0,
        "a.txt\nb.txt\n",
    );
    for line in [
        "DiR/b/o:n *.txt",
        "dir /b/o:n *.txt",
        "cmd/d/cdir/b/o:n *.txt",
        "call dir/b/o:n *.txt",
        "if exist a.txt dir/b/o:n *.txt",
        "dir/b/o:n *.txt|sort",
    ] {
        expect(&root.run(&["/c", line]), 0, "a.txt\nb.txt\n");
    }
    expect(&root.run(&["/c", "set/a 24/3/2"]), 0, "4\n");
    expect(&root.run(&["/c", "echo/a/b"]), 0, "a/b\n");
    expect(
        &root.run(&["/c", r#"findstr/c:"foo/bar" a.txt"#]),
        0,
        "foo/bar\n",
    );
    expect(
        &root.run(&["/c", "start/b/wait cmd /c echo a/b"]),
        0,
        "a/b\n",
    );
    root.write(
        "test.cmd",
        "@echo off\r\nset DIRCMD=/b/o:-n\r\ndir *.txt\r\n",
    );
    expect(&root.run(&["test.cmd"]), 0, "b.txt\na.txt\n");
}

#[cfg(unix)]
#[test]
fn compact_switches_leave_native_programs_and_paths_intact() {
    use std::os::unix::fs::PermissionsExt;
    let root = Fixture::new();
    for directory in ["dir", "del", "src", "dst", "bin"] {
        fs::create_dir(root.0.join(directory)).unwrap();
    }
    for program in ["dir/w", "del/q", "findstr", "bin/tool"] {
        root.write(program, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n");
        fs::set_permissions(root.0.join(program), fs::Permissions::from_mode(0o755)).unwrap();
    }
    root.write("src/a", "data\n");
    root.write("src/b", "other\n");
    root.write("src/q", "keep\n");
    root.write("del/f", "ordinary file");
    assert!(!root.run(&["/c", "del/f src/q"]).status.success());
    assert!(root.0.join("src/q").exists());
    root.write("dir/b.cmd", "@echo off\r\necho local batch\r\n");
    for program in ["dir/w", "./dir/w", "del/q", "bin/tool"] {
        expect(
            &root.run(&["/c", &format!("{program} src/q /s/q")]),
            0,
            "src/q\n/s/q\n",
        );
    }
    expect(&root.run(&["/c", "dir/b"]), 0, "local batch\n");
    expect(&root.run(&["/c", "findstr/i src/a"]), 0, "/i\nsrc/a\n");
    let source = root.0.join("src");
    let listing = format!("dir/b/o:n \"{}/*.txt\"", source.display());
    root.write("src/one.txt", "one\n");
    expect(&root.run(&["/c", &listing]), 0, "one.txt\n");
    expect(
        &root.run(&["/c", "copy/y/b src/a dst/b >nul & type dst/b"]),
        0,
        "data\n",
    );
    expect(&root.run(&["/c", "del/f/q src/b"]), 0, "");
    assert!(!source.join("b").exists());
    assert!(source.join("q").exists());
    assert!(source.join("a").exists());
    let dest = root.0.join("dst");
    let copy = format!("xcopy/q/y {}/a {}/ >nul", source.display(), dest.display());
    expect(&root.run(&["/c", &copy]), 0, "");
    assert_eq!(fs::read(dest.join("a")).unwrap(), b"data\n");
    expect(
        &root.run(&["/c", "start/b/wait /bin/echo /b/s src/a"]),
        0,
        "/b/s src/a\n",
    );
}

#[test]
fn compact_help_and_invalid_groups_do_not_modify_files() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("src")).unwrap();
    root.write("src/item", "keep");
    for (name, flags) in [
        ("dir", "w"),
        ("copy", "y"),
        ("move", "y"),
        ("rd", "s"),
        ("erase", "f"),
        ("xcopy", "l"),
    ] {
        let help = root.run(&["/c", &format!("{name} /?")]);
        let joined = root.run(&["/c", &format!("{name}/{flags}/? src")]);
        assert_eq!(joined, help, "{name}");
    }
    for command in ["robocopy/l/njh/njs src dst", "robocopy src dst /l/njh/njs"] {
        assert_eq!(root.run(&["/c", command]).status.code(), Some(16));
        assert!(!root.0.join("dst").exists());
    }
    assert_eq!(
        text(&root.run(&["/c", "dir/b/zz"]).stderr),
        "Invalid switch - \"zz\".\n"
    );
    assert!(root.0.join("src/item").exists());
}

#[test]
fn compact_invalid_suffixes_stop_before_file_operations() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("src")).unwrap();
    root.write("src/item", "keep");
    for command in [
        "del/q/nope src/item",
        "erase /f/q/nope src/item",
        "rd/s/q/nope src",
        "rmdir /s/q/ src",
        "move/y/nope src/item out",
        "copy/y/nope src/item out",
        "xcopy/l/unknown src/item out",
    ] {
        let result = root.run(&["/c", command]);
        assert!(!result.status.success(), "{command}: {result:?}");
        assert!(!root.0.join("out").exists(), "{command}");
        assert_eq!(
            fs::read(root.0.join("src/item")).unwrap(),
            b"keep",
            "{command}"
        );
    }
}

#[cfg(unix)]
#[test]
fn compact_switch_values_and_program_boundaries() {
    let root = Fixture::new();
    root.write("a", "A/B\n");
    let result = root.run(&["/c", r#"findstr/i/n/c:"a/b" a"#]);
    assert_eq!(text(&result.stdout), "1:A/B\n");
    assert!(
        !root
            .run(&["/c", "start/wait/b/bin/echo bad"])
            .status
            .success()
    );

    // A slash in an exclusion filename must not invoke XCOPY help.
    root.write("?", "unmatched\n");
    fs::create_dir(root.0.join("dst")).unwrap();
    let command = format!("xcopy/l/exclude:{}/? a dst", root.0.display());
    expect(&root.run(&["/c", &command]), 0, "a\n1 File(s)\n");
    assert!(!root.0.join("dst/a").exists());
}

#[test]
fn copy_compact_modes_use_the_first_letter_and_keep_slash_boundaries() {
    let root = Fixture::new();
    root.write("item", "data");
    for (flags, expected, bytes) in [
        ("/any", "        1 file(s) copied.\n", &b"data\x1a"[..]),
        ("/bzz", "        1 file(s) copied.\n", b"data"),
        (
            "/zz/b",
            "\r  0% copied \r100% copied         1 file(s) copied.\n",
            b"data",
        ),
    ] {
        expect(
            &root.run(&["/c", &format!("copy{flags}/y item out")]),
            0,
            expected,
        );
        assert_eq!(fs::read(root.0.join("out")).unwrap(), bytes);
    }
    for flags in ["/ybb", "/-yd", "/b//y", "/y/nope"] {
        expect(
            &root.run(&["/c", &format!("copy{flags} item out")]),
            1,
            "The syntax of the command is incorrect.\n",
        );
        assert_eq!(fs::read(root.0.join("out")).unwrap(), b"data");
    }
}

#[test]
fn recursive_xcopy_applies_the_literal_filename_in_each_directory() {
    let root = Fixture::new();
    for directory in ["src/deep", "src/empty", "dst"] {
        fs::create_dir_all(root.0.join(directory)).unwrap();
    }
    root.write("src/a.txt", "root");
    root.write("src/deep/a.txt", "nested");
    root.write("src/deep/b.txt", "unrelated");
    expect(
        &root.run(&["/c", r"xcopy/e/q/y src\a.txt dst"]),
        0,
        "2 File(s) copied\n",
    );
    assert_eq!(fs::read(root.0.join("dst/a.txt")).unwrap(), b"root");
    assert_eq!(fs::read(root.0.join("dst/deep/a.txt")).unwrap(), b"nested");
    assert!(root.0.join("dst/empty").is_dir());
    assert!(!root.0.join("dst/deep/b.txt").exists());
}

#[test]
fn compact_diagnostics_keep_the_unparsed_suffix() {
    let root = Fixture::new();
    root.write("keep", "unchanged");
    for (command, suffix) in [
        ("dir /a:-dxo:n", ":n"),
        ("dir /o:-nz", "z"),
        ("del /a:rqz keep", "qz"),
        ("erase /sqP keep", "sqP"),
        ("rd /qqf keep", "qqf"),
    ] {
        let output = root.run(&["/c", command]);
        assert_eq!(
            text(&output.stderr),
            format!("Parameter format not correct - \"{suffix}\".\n"),
            "{command}"
        );
    }
    expect(&root.run(&["/c", "dir /x /b keep"]), 0, "keep\n");
    expect(
        &root.run(&["/c", "attrib /z /l /q +h keep"]),
        0,
        "Parameter format not correct -\n",
    );
    let result = root.run(&["/c", "robocopy src dst /xf a b /s/zz"]);
    assert_eq!(result.status.code(), Some(16));
    assert!(text(&result.stdout).starts_with("\nERROR : Invalid Parameter #6 : \"/s/zz\"\n"));
    assert!(text(&result.stdout).contains("/MIR can DELETE files"));
    assert_eq!(fs::read(root.0.join("keep")).unwrap(), b"unchanged");
}

#[test]
fn move_rejects_duplicate_and_misplaced_overwrite_switches_before_moving() {
    let root = Fixture::new();
    root.write("item", "keep");
    for command in [
        "move /-y /y /-y item out",
        "move /y /y item out",
        "move item /y out",
        "move item out /-y",
    ] {
        let output = root.run(&["/c", command]);
        assert_eq!(output.status.code(), Some(1), "{command}");
        assert_eq!(
            text(&output.stderr),
            "The syntax of the command is incorrect.\n"
        );
        assert_eq!(fs::read(root.0.join("item")).unwrap(), b"keep");
        assert!(!root.0.join("out").exists());
    }
    root.write(
        "override.cmd",
        "@echo off\r\nset COPYCMD=/-Y\r\nmove /y item out\r\n",
    );
    root.write("out", "old");
    assert!(root.run(&["override.cmd"]).status.success());
    assert_eq!(fs::read(root.0.join("out")).unwrap(), b"keep");
}

#[test]
fn recursive_xcopy_rejects_missing_and_cyclic_sources_before_writing() {
    let root = Fixture::new();
    fs::create_dir_all(root.0.join("src/deep")).unwrap();
    fs::create_dir(root.0.join("dst")).unwrap();
    root.write("src/deep/item", "nested");
    root.write("src/other", "keep");
    for (command, message) in [
        (r"xcopy/e/y src\item dst", "File not found - item"),
        (
            r"xcopy/s/y src\other src\deep",
            "Cannot perform a cyclic copy",
        ),
        (r"xcopy/e/y src\* src\new\", "Cannot perform a cyclic copy"),
    ] {
        let result = root.run(&["/c", command]);
        assert_eq!(result.status.code(), Some(4), "{result:?}");
        assert_eq!(text(&result.stdout), "0 File(s) copied\n");
        assert_eq!(text(&result.stderr), format!("{message}\n"));
    }
    assert!(!root.0.join("src/new").exists());
    assert!(!root.0.join("src/deep/other").exists());
    assert_eq!(fs::read_dir(root.0.join("dst")).unwrap().count(), 0);
    root.write("src/item", "root");
    expect(
        &root.run(&["/c", r"xcopy/s/q/y src\item dst\renamed*"]),
        0,
        "2 File(s) copied\n",
    );
    assert_eq!(fs::read(root.0.join("dst/renamed")).unwrap(), b"root");
    assert_eq!(
        fs::read(root.0.join("dst/deep/renamed")).unwrap(),
        b"nested"
    );
}
