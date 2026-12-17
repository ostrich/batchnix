use super::support::*;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;

#[test]
fn command_help_uses_one_body_for_both_routes_and_all_aliases() {
    let root = Fixture::new();
    let listing = root.run(&["/C", "HELP"]);
    assert!(listing.status.success());
    let listing = text(&listing.stdout);
    let (builtins, companions) = listing
        .strip_prefix("Shell commands\n")
        .unwrap()
        .split_once("\nBundled companion commands\n")
        .unwrap();
    let mut bodies = BTreeMap::new();
    let mut script = String::from("@echo off\r\n");
    let mut expected_errorlevels = Vec::new();

    for (names, builtin) in [(builtins, true), (companions, false)] {
        for name in names.split_whitespace() {
            let usage_status = match name {
                "COMP" => 2,
                "FC" => -1,
                "ROBOCOPY" => 16,
                "FOR" | "IF" | "REM" => 0,
                _ => i32::from(builtin),
            };
            let help_status =
                i32::from(!matches!(name, "CHOICE" | "FORFILES" | "TIMEOUT" | "WHERE"));
            let usage = format!("{name} /?");
            let help = format!("HELP {name}");
            let output = root.run(&["/C", &usage]);
            let body = text(&output.stdout);
            assert!(body.lines().any(|line| !line.trim().is_empty()), "{usage}");
            expect(&output, native_status(usage_status), &body);
            expect(
                &root.run(&["/C", &format!("{name}/?")]),
                native_status(usage_status),
                &body,
            );
            expect(&root.run(&["/C", &help]), help_status, &body);
            bodies.insert(name, body);

            for (command, errorlevel) in [
                (
                    &usage,
                    if builtin && name != "HELP" {
                        37
                    } else {
                        usage_status
                    },
                ),
                (&help, help_status),
            ] {
                write!(
                    script,
                    "cmd /d /c exit 37\r\n{command}\r\necho HELPSTATUS=[%ERRORLEVEL%]\r\n"
                )
                .unwrap();
                expected_errorlevels.push(errorlevel);
            }
        }
    }
    for (canonical, alias) in [
        ("CD", "CHDIR"),
        ("DEL", "ERASE"),
        ("MD", "MKDIR"),
        ("RD", "RMDIR"),
        ("REN", "RENAME"),
    ] {
        assert_eq!(bodies[canonical], bodies[alias], "{alias}");
    }
    root.write("help-status.cmd", &script);
    let output = root.run(&["help-status.cmd"]);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let status_lines: Vec<_> = text(&output.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("HELPSTATUS=[")?.strip_suffix(']'))
        .map(|status| status.parse::<i32>().unwrap())
        .collect();
    assert_eq!(status_lines, expected_errorlevels);

    assert!(bodies["FINDSTR"].contains("  /S "));
    assert!(bodies["FINDSTR"].contains("  /M "));
    assert!(bodies["DIR"].contains("  /R          Lists alternate data streams. Windows only."));
    assert!(
        bodies["START"]
            .contains("  /MAX         Accepted. The window uses its default presentation.")
    );
}

#[test]
fn command_help_handles_redirections_and_compatible_spellings() {
    let root = Fixture::new();
    for (name, help) in [
        ("IF", include_str!("../../src/commands/help/if.txt")),
        ("FOR", include_str!("../../src/commands/help/for.txt")),
        ("REM", include_str!("../../src/commands/help/rem.txt")),
    ] {
        let windows_bytes = help.replace('\n', "\r\n");
        for command in [
            format!("{name} /? >help.txt"),
            format!("{name} /?>help.txt"),
            format!(">help.txt {name} /?"),
        ] {
            expect(&root.run(&["/C", &command]), 0, "");
            assert_eq!(
                fs::read(root.0.join("help.txt")).unwrap(),
                windows_bytes.as_bytes(),
                "{command}"
            );
            fs::remove_file(root.0.join("help.txt")).unwrap();
        }
    }
    expect(
        &root.run(&["/C", "REM ordinary comment >ignored.txt"]),
        0,
        "",
    );
    assert!(!root.0.join("ignored.txt").exists());
    expect(
        &root.run(&["/C", "ECHO/?"]),
        1,
        include_str!("../../src/commands/help/echo.txt"),
    );
    expect(
        &root.run(&["/C", "ECHO/ordinary text"]),
        0,
        "ordinary text\n",
    );
    expect(
        &root.run(&["/C", r#"FINDSTR.EXE "/?""#]),
        0,
        include_str!("../../src/commands/help/findstr.txt"),
    );
    expect(
        &root.run(&["/C", "CHCP.COM /?"]),
        0,
        include_str!("../../src/commands/help/chcp.txt"),
    );
}

fn native_status(code: i32) -> i32 {
    if cfg!(windows) { code } else { code & 255 }
}
