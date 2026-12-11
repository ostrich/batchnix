use super::support::*;
use std::fs;

#[test]
fn copy_commands_preserve_hard_linked_sources() {
    for (command, destination, status) in [
        ("copy /y", "alias.txt", 1),
        ("copy /v /y", "alias.txt", 1),
        ("copy /a /y", "alias.txt", 1),
        ("copy /y", "dest", 1),
        ("xcopy /y", "alias.txt", 4),
        ("xcopy /y", "dest", 4),
    ] {
        let root = Fixture::new();
        root.write("source.txt", "keep the source contents");
        let source = root.0.join("source.txt");
        let alias = if destination == "dest" {
            fs::create_dir(root.0.join("dest")).unwrap();
            root.0.join("dest").join("source.txt")
        } else {
            root.0.join(destination)
        };
        fs::hard_link(&source, &alias).unwrap();
        let output = root.run(&["/C", &format!("{command} source.txt {destination}")]);
        assert_eq!(fs::read(&source).unwrap(), b"keep the source contents");
        assert_eq!(fs::read(&alias).unwrap(), b"keep the source contents");
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        assert!(!output.stderr.is_empty(), "{output:?}");
    }
}

#[cfg(unix)]
#[test]
fn concatenation_preserves_link_aliases_and_allows_the_original_name() {
    let root = Fixture::new();
    root.write("real", "first");
    root.write("extra", "second");
    std::os::unix::fs::symlink("real", root.0.join("link")).unwrap();
    fs::hard_link(root.0.join("real"), root.0.join("alias")).unwrap();
    for command in [
        "copy /b real+extra link",
        "copy /b link+extra real",
        "copy /b link+extra link",
        "copy /b real+extra alias",
        "copy /b extra+link real /y",
    ] {
        let output = root.run(&["/c", command]);
        assert_eq!(output.status.code(), Some(1), "{command}: {output:?}");
        assert!(root.0.join("link").is_symlink());
        for name in ["real", "alias", "link"] {
            assert_eq!(fs::read(root.0.join(name)).unwrap(), b"first");
        }
    }
    assert!(
        root.run(&["/c", "copy /b real+extra real"])
            .status
            .success()
    );
    assert_eq!(fs::read(root.0.join("real")).unwrap(), b"firstsecond");
}

#[test]
fn copy_wildcards_distinguish_joined_and_individual_destinations() {
    let root = Fixture::new();
    root.write("a.txt", "A\x1aignored");
    root.write("b.txt", "B\x1aignored");
    fs::create_dir(root.0.join("ab.txt")).unwrap();
    fs::create_dir(root.0.join("dest")).unwrap();
    for (command, count) in [
        ("copy /y *.txt joined.bin", 1),
        ("copy /y *.txt dest", 2),
        ("copy /y *.txt *.out", 2),
    ] {
        expect(
            &root.run(&["/C", command]),
            0,
            &format!("a.txt\nb.txt\n        {count} file(s) copied.\n"),
        );
    }
    for (path, expected) in [
        ("joined.bin", &b"AB\x1a"[..]),
        ("dest/a.txt", &b"A\x1aignored"[..]),
        ("dest/b.txt", &b"B\x1aignored"[..]),
        ("a.out", &b"A\x1aignored"[..]),
        ("b.out", &b"B\x1aignored"[..]),
    ] {
        assert_eq!(fs::read(root.0.join(path)).unwrap(), expected, "{path}");
    }
}

#[test]
fn copy_modes_apply_to_the_surrounding_operands() {
    for (command, expected, shown) in [
        ("copy /a a.txt out.bin /b", &b"A"[..], ""),
        ("copy /b a.txt out.bin /a", &b"A\x1aXA"[..], ""),
        (
            "copy /a a.txt+/b b.txt out.bin",
            &b"A\x1aXAB\x1aYB"[..],
            "a.txt\nb.txt\n",
        ),
        (
            "copy a.txt /a + b.txt /b out.bin /a",
            &b"AB\x1aYB\x1a"[..],
            "a.txt\nb.txt\n",
        ),
        (
            "copy a.txt/b+b.txt/a out.bin",
            &b"A\x1aXAB\x1a"[..],
            "a.txt\nb.txt\n",
        ),
        (
            "copy \"c+d.dat\"+b.txt out.bin /b",
            &b"CB"[..],
            "c+d.dat\nb.txt\n",
        ),
    ] {
        let root = Fixture::new();
        root.write("a.txt", "A\x1aXA");
        root.write("b.txt", "B\x1aYB");
        root.write("c+d.dat", "C\x1aZC");
        expect(
            &root.run(&["/C", command]),
            0,
            &format!("{shown}        1 file(s) copied.\n"),
        );
        assert_eq!(
            fs::read(root.0.join("out.bin")).unwrap(),
            expected,
            "{command}"
        );
    }
}

#[test]
fn del_requires_explicit_permission_to_remove_read_only_files() {
    for (switches, remove) in [("", false), ("/a", false), ("/a:r", true), ("/f", true)] {
        let root = Fixture::new();
        root.write("marked.txt", "keep this read-only file");
        root.write("writable.txt", "remove the writable file");
        let marked = root.0.join("marked.txt");
        let mut permissions = marked.metadata().unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&marked, permissions).unwrap();
        let command = if remove {
            format!("del {switches} marked.txt")
        } else {
            format!("del {switches} *.txt")
        };
        let output = root.run(&["/C", &command]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        if remove {
            assert!(!marked.exists(), "{output:?}");
            assert!(root.0.join("writable.txt").exists());
            assert!(output.stderr.is_empty(), "{output:?}");
        } else {
            assert_eq!(fs::read(&marked).unwrap(), b"keep this read-only file");
            assert!(!root.0.join("writable.txt").exists(), "{output:?}");
            assert_eq!(text(&output.stderr), "Access is denied.\n");
            assert!(text(&output.stdout).trim_end().ends_with("marked.txt"));
            root.run(&["/C", "del /f marked.txt"]);
        }
    }
}

#[test]
fn directory_companions() {
    let root = Fixture::new();
    fs::create_dir_all(root.0.join("source/nested")).unwrap();
    fs::create_dir_all(root.0.join("source/empty")).unwrap();
    root.write("source/a.txt", "aaa\n");
    root.write("source/nested/b.txt", "bbb\n");

    let copied = root.run(&["/C", "xcopy source backup /e /i /y /q"]);
    expect(&copied, 0, "2 File(s) copied\n");
    assert!(root.0.join("backup/empty").is_dir());
    assert_eq!(
        fs::read(root.0.join("backup/nested/b.txt")).unwrap(),
        b"bbb\n"
    );

    let listing = root.run(&["/C", "tree /a /f backup"]);
    let output = text(&listing.stdout);
    assert!(listing.status.success());
    assert!(output.contains("a.txt") && output.contains("\\---nested") && output.contains("b.txt"));

    expect(
        &root.run(&[
            "/C",
            r#"forfiles /p backup /m *.txt /s /c "cmd /c echo @fname""#,
        ]),
        0,
        "\n\"a\"\n\"b\"\n",
    );
}

#[test]
fn overwrite_all_applies_to_later_files_in_each_transfer_command() {
    for command in ["copy /-y", "move /-y", "xcopy /-y /q"] {
        let root = Fixture::new();
        fs::create_dir(root.0.join("source")).unwrap();
        fs::create_dir(root.0.join("target")).unwrap();
        for name in ["first.txt", "second.txt"] {
            root.write(&format!("source/{name}"), "replacement");
            root.write(&format!("target/{name}"), "old");
        }
        root.write("answers.txt", "all\r\nno\r\n");
        let output = root.run(&[
            "/C",
            &format!("{command} source\\*.txt target <answers.txt"),
        ]);
        assert!(output.status.success(), "{command}: {output:?}");
        assert_eq!(
            text(&output.stdout).matches("Overwrite ").count(),
            1,
            "{output:?}"
        );
        for name in ["first.txt", "second.txt"] {
            assert_eq!(
                fs::read(root.0.join("target").join(name)).unwrap(),
                b"replacement"
            );
        }
    }
}

#[test]
fn xcopy_continue_on_error_advances_after_readonly_destination() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("source")).unwrap();
    fs::create_dir(root.0.join("target")).unwrap();
    root.write("source/first.txt", "first");
    root.write("source/second.txt", "second");
    root.write("target/first.txt", "read only");
    let blocked = root.0.join("target/first.txt");
    let original = fs::metadata(&blocked).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&blocked, readonly).unwrap();

    let output = root.run(&["/C", "xcopy /c /y /q source\\*.txt target"]);
    fs::set_permissions(&blocked, original).unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!output.stderr.is_empty(), "{output:?}");
    assert_eq!(fs::read(&blocked).unwrap(), b"read only");
    assert_eq!(
        fs::read(root.0.join("target/second.txt")).unwrap(),
        b"second"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn move_across_devices_removes_source_after_copy_succeeds() -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let root = Fixture::new();
    let Ok(target) = tempfile::tempdir_in("/dev/shm") else {
        return Ok(());
    };
    if root.0.metadata()?.dev() == target.path().metadata()?.dev() {
        return Ok(());
    }
    let destination = target.path().join("moved.txt");
    root.write("source.txt", "source data");
    let command = format!("move /y source.txt \"{}\"", destination.display());
    let output = root.run(&["/C", &command]);
    expect(&output, 0, "        1 file(s) moved.\n");
    assert_eq!(fs::read(destination)?, b"source data");
    assert!(!root.0.join("source.txt").exists());
    Ok(())
}
