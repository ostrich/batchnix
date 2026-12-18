//! Native executable fallbacks use a controlled PATH and private configuration.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

use super::support::{Fixture, binary, text};

fn fixture() -> Fixture {
    let root = Fixture::new();
    for dir in ["bin", ".config/batchnix", "custom/batchnix"] {
        fs::create_dir_all(root.0.join(dir)).unwrap();
    }
    for name in ["bin/probe", "bin/other probe", "probe"] {
        root.write(
            name,
            &format!("#!/bin/sh\nprintf '%s\\n' '{name}' \"$@\"\n"),
        );
        fs::set_permissions(root.0.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    root
}

fn command(root: &Fixture) -> Command {
    let mut cmd = Command::new(binary());
    cmd.current_dir(&root.0)
        .env("HOME", &root.0)
        .env_remove("XDG_CONFIG_HOME")
        .env("PATH", root.0.join("bin"));
    cmd
}

fn check(output: Output, expected: &str) {
    assert!(output.status.success(), "{output:?}");
    assert_eq!(text(&output.stdout), expected, "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn fallback_is_shared_by_where_call_start_and_child_shells() {
    let root = fixture();
    for line in [
        r#"Tool.exe "a b""#,
        r#"call TOOL.EXE "a b""#,
        r#"start /b /wait tool.exe "a b""#,
        r#"start /b /wait cmd /c tool.exe "a b""#,
        r#"cmd /c tool.exe "a b""#,
    ] {
        check(
            command(&root)
                .args(["-n", "-x", "tool.exe=probe", "/c", line])
                .output()
                .unwrap(),
            "bin/probe\na b\n",
        );
    }
    root.write(
        "test.cmd",
        r#"@echo off
for /f "delims=" %%A in ('where tool.exe 2^>nul') do (
  set "resolved=%%A"
)
"%resolved%" "a b"
"#,
    );
    check(
        command(&root)
            .args(["--no-config", "--exe", "tool.exe=probe", "test.cmd"])
            .output()
            .unwrap(),
        "bin/probe\na b\n",
    );
    check(
        command(&root)
            .args([
                "-n",
                "-x",
                "tool.exe=probe",
                "/c",
                "where /q TOOL.exe && where tool.exe",
            ])
            .output()
            .unwrap(),
        &format!("{}\n", root.0.join("bin/probe").display()),
    );
}

#[test]
fn config_priority_and_opt_out() {
    let root = fixture();
    let config = "[executables]\n\"tool.exe\" = \"probe\"\n";
    root.write(".config/batchnix/batchnix.toml", config);
    root.write(
        "custom/batchnix.toml",
        "[executables]\n\"tool.exe\" = false\n",
    );
    root.write("custom/batchnix/batchnix.toml", config);
    root.write(".config/batchnix.toml", "broken");
    root.write("batchnix.toml", "broken");
    check(
        command(&root).args(["/c", "tool.exe"]).output().unwrap(),
        "bin/probe\n",
    );
    for invalid_home in ["", "relative"] {
        check(
            command(&root)
                .env("XDG_CONFIG_HOME", invalid_home)
                .args(["/c", "tool.exe"])
                .output()
                .unwrap(),
            "bin/probe\n",
        );
    }
    root.write(".config/batchnix/batchnix.toml", "[invalid");
    check(
        command(&root)
            .env("XDG_CONFIG_HOME", root.0.join("custom"))
            .args(["/c", "tool.exe"])
            .output()
            .unwrap(),
        "bin/probe\n",
    );
    root.write(".config/batchnix/batchnix.toml", config);
    for args in [vec!["-n"], vec!["-c", "custom/batchnix.toml"]] {
        assert!(
            !command(&root)
                .args(args)
                .args(["/c", "where /q tool.exe"])
                .status()
                .unwrap()
                .success()
        );
    }
    let assignment = format!("TOOL.EXE={}", root.0.join("bin/other probe").display());
    check(
        command(&root)
            .args([
                "--exe",
                "tool.exe=probe",
                "-x",
                &assignment,
                "--config",
                ".config/batchnix/batchnix.toml",
                "/c",
                "tool.exe",
            ])
            .output()
            .unwrap(),
        "bin/other probe\n",
    );
    root.write(".config/batchnix/batchnix.toml", "[invalid");
    check(
        command(&root)
            .args(["-n", "-x", "tool.exe=probe", "/c", "tool.exe"])
            .output()
            .unwrap(),
        "bin/probe\n",
    );
}

#[test]
fn real_programs_win_and_file_searches_stay_literal() {
    let root = fixture();
    let run = |line| {
        command(&root)
            .args(["-n", "-x", "tool.exe=probe", "/c", line])
            .output()
            .unwrap()
    };
    for line in [
        "./tool.exe",
        r#"sub\tool.exe"#,
        "where /q *.exe",
        "where /q /r . tool.exe",
        "where /q $PATH:tool.exe",
        "where /q tool",
    ] {
        let output = run(line);
        assert!(!output.status.success(), "{line}: {output:?}");
    }
    fs::copy(root.0.join("bin/other probe"), root.0.join("bin/tool.exe")).unwrap();
    check(run("tool.exe"), "bin/other probe\n");
    check(
        run("where tool.exe"),
        &format!("{}\n", root.0.join("bin/tool.exe").display()),
    );
    fs::copy(root.0.join("probe"), root.0.join("tool.exe")).unwrap();
    check(run("tool.exe"), "probe\n");
}

#[test]
fn mappings_follow_path_and_do_not_expand_pathext_or_recurse() {
    let root = fixture();
    root.write("bin/script.cmd", "@echo wrong\n");
    root.write("bin/plain", "not executable");
    for target in ["script", "plain", "other.exe", "tool.exe"] {
        let out = command(&root)
            .args([
                "-n",
                "-x",
                "other.exe=probe",
                "-x",
                &format!("tool.exe={target}"),
                "/c",
                "where /q tool.exe",
            ])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{target}: {out:?}");
    }
    root.write("scope.cmd","@echo off\nsetlocal\nset PATH=custom\nwhere /q tool.exe && exit /b 8\nendlocal\ntool.exe\n");
    check(
        command(&root)
            .args(["-n", "-x", "tool.exe=probe", "scope.cmd"])
            .output()
            .unwrap(),
        "bin/probe\n",
    );
}

#[test]
fn invalid_configuration_stops_before_execution() {
    let root = fixture();
    for contents in [
        "[broken",
        "[typo]",
        "[executables]\n\"a.exe\"=true",
        "[executables]\n\"a.exe\"=\"x\"\n\"A.exe\"=\"y\"",
    ] {
        root.write("bad.toml", contents);
        let out = command(&root)
            .args(["-c", "bad.toml", "/c", "echo wrong"])
            .output()
            .unwrap();
        assert!(
            !out.status.success()
                && text(&out.stderr).contains("bad.toml")
                && out.stdout.is_empty(),
            "{out:?}"
        );
    }
    for args in [
        vec!["-c", "missing"],
        vec!["-n", "-c", "bad.toml"],
        vec!["-x", "foo"],
        vec!["-x", "tool.exe="],
        vec!["-x", "tool.exe=./probe"],
        vec!["-x", "dir/tool.exe=probe"],
        vec!["-x", "*.exe=probe"],
    ] {
        let out = command(&root)
            .args(args)
            .args(["/c", "echo wrong"])
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    }
}
