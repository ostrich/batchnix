//! Cross-command invariants outside the stock command-specific corpora.
use super::support::Fixture;
#[cfg(unix)]
use std::fs;

#[cfg(unix)]
#[test]
fn rename_and_declined_move_preserve_link_targets() {
    use std::os::unix::fs::symlink;
    for command in ["ren link real", "move /-y link real", "move /y link real"] {
        let f = Fixture::new();
        f.write("real", "original");
        symlink("real", f.0.join("link")).unwrap();
        f.run_with_input(&["/c", command], b"N\r\n");
        assert_eq!(fs::read_to_string(f.0.join("real")).unwrap(), "original");
        assert_eq!(
            fs::read_link(f.0.join("link")).unwrap(),
            std::path::Path::new("real")
        );
    }
}

#[cfg(unix)]
#[test]
fn mapped_operands_use_drive_semantics() {
    let f = Fixture::new();
    for dir in ["root/src", "root/dst/keep", "root/bin"] {
        fs::create_dir_all(f.0.join(dir)).unwrap();
    }
    f.write("root/src/private.txt", "private");
    f.write("root/dst/local.txt", "local");
    f.write("root/dst/keep/a", "keep");
    f.write("root/bin/Example.CmD", "@echo found");
    let mapping = format!("C={}", f.0.join("root").display());
    let run = |cmd| f.run(&["--drive", &mapping, "/c", cmd]);
    let result = run(
        r"robocopy C:\src C:\dst /mir /xf C:\src\private.* C:\dst\local.txt /xd C:\dst\keep /r:0",
    );
    assert!(result.status.code().unwrap() < 8);
    assert!(!f.0.join("root/dst/private.txt").exists());
    assert!(f.0.join("root/dst/local.txt").exists());
    assert!(f.0.join("root/dst/keep/a").exists());
    let result = run(r#"C: & set "PATH=C:\bin"&example"#);
    assert_eq!(result.stdout, b"found\n");
    let result = run(r"attrib C:\..");
    assert!(
        String::from_utf8_lossy(&result.stdout)
            .trim()
            .ends_with(r"C:\")
    );
}

#[cfg(unix)]
#[test]
fn owner_readonly_is_consistent_with_group_write() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.write("old", "old");
    f.write("new", "new");
    fs::set_permissions(f.0.join("old"), fs::Permissions::from_mode(0o664)).unwrap();
    let result = f.run(&["/c", "attrib +r old & move /y new old"]);
    assert!(!result.status.success());
    assert_eq!(fs::read_to_string(f.0.join("old")).unwrap(), "old");
    assert!(f.run(&["/c", "xcopy new old /y /r"]).status.success());
    assert_eq!(fs::read_to_string(f.0.join("old")).unwrap(), "new");
}

#[test]
fn chaining_replaces_only_the_current_batch_frame() {
    let f = Fixture::new();
    f.write(
        "outer.cmd",
        "@echo off\nset n=0\ncall inner.cmd one\necho returned %n%\n",
    );
    f.write(
        "inner.cmd",
        "@echo off\nset /a n+=1\nif %n% lss 100 inner.cmd two\necho %1 %n%\n",
    );
    let out = f.run(&["outer.cmd"]);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace('\r', ""),
        "two 100\nreturned 100\n"
    );
    assert!(out.stderr.is_empty());
}

#[test]
fn recursive_for_sees_changes_to_later_directories() {
    let f = Fixture::new();
    f.write("test.cmd", "@echo off\nmd sub\necho first>first.txt\nfor /r %%i in (*.txt) do (\necho %%~nxi\necho next>sub\\next.txt\n)\n");
    let result = f.run(&["test.cmd"]);
    assert_eq!(
        String::from_utf8_lossy(&result.stdout).replace('\r', ""),
        "first.txt\nnext.txt\n"
    );
}

#[test]
fn chain_keeps_redirects_and_unwinds_at_call_return() {
    let f = Fixture::new();
    f.write(
        "a.cmd",
        "@echo off\nset v=outer\ncall b.cmd\necho %v%\ntype result\n",
    );
    f.write(
        "b.cmd",
        "setlocal\nset v=inner\nc.cmd >result\necho unreachable\n",
    );
    f.write("c.cmd", "echo %v%\n");
    let result = f.run(&["a.cmd"]);
    assert_eq!(
        String::from_utf8_lossy(&result.stdout).replace('\r', ""),
        "outer\ninner\n"
    );
}

#[cfg(unix)]
#[test]
fn dangling_entries_are_renamed_and_never_silently_overwritten() {
    let f = Fixture::new();
    std::os::unix::fs::symlink("missing", f.0.join("broken")).unwrap();
    f.write("data", "original");
    assert!(!f.run(&["/c", "ren data broken"]).status.success());
    assert!(f.run(&["/c", "ren broken saved"]).status.success());
    assert_eq!(
        fs::read_link(f.0.join("saved")).unwrap(),
        std::path::Path::new("missing")
    );
    assert_eq!(fs::read_to_string(f.0.join("data")).unwrap(), "original");
}

#[cfg(target_os = "linux")]
#[test]
fn cross_device_move_stages_data_and_preserves_link_text() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    let f = Fixture::new();
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
        return;
    };
    if f.0.metadata().unwrap().dev() == other.path().metadata().unwrap().dev() {
        return;
    }
    let target = other.path().join("target");
    fs::write(&target, "old").unwrap();
    let command = format!("move /y source \"{}\"", target.display());
    f.write("source", "new");
    let source = f.0.join("source");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&source).is_err() {
        assert!(!f.run(&["/c", &command]).status.success());
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
        assert!(source.exists());
    }
    fs::set_permissions(&source, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(f.run(&["/c", &command]).status.success());
    assert_eq!(fs::read_to_string(&target).unwrap(), "new");
    assert!(!source.exists());
    symlink("relative", &source).unwrap();
    assert!(f.run(&["/c", &command]).status.success());
    assert_eq!(
        fs::read_link(&target).unwrap(),
        std::path::Path::new("relative")
    );
    assert!(source.symlink_metadata().is_err());
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn archive_selection_and_copy_masks_share_attrib_state() {
    let f = Fixture::new();
    fs::create_dir(f.0.join("src")).unwrap();
    let run = |cmd: &str| f.run(&["/c", cmd]);
    assert!(run("echo text>src/a.txt").status.success());
    f.write("src/b.txt", "untouched");
    let out = run("robocopy src dst /m /a+:h /r:0");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(f.0.join("dst/a.txt").exists() && !f.0.join("dst/b.txt").exists());
    let flags = |path: &str| {
        String::from_utf8(run(&format!("attrib {path}")).stdout)
            .unwrap()
            .split_at(20)
            .0
            .to_owned()
    };
    assert!(!flags("src/a.txt").contains('A'));
    assert!(flags("dst/a.txt").contains('H'));
    assert!(run("attrib +a src/b.txt").status.success());
    assert_eq!(
        run("robocopy src dst /ia:a /a-:a /r:0").status.code(),
        Some(1)
    );
    assert!(!flags("dst/b.txt").contains('A'));
    assert_eq!(
        run("robocopy dst filtered /xa:h /r:0").status.code(),
        Some(1)
    );
    assert!(!f.0.join("filtered/a.txt").exists());
}

#[cfg(unix)]
#[test]
fn following_a_source_link_copies_the_target_flags() {
    let f = Fixture::new();
    f.write("source", "data");
    std::os::unix::fs::symlink("source", f.0.join("link")).unwrap();
    assert!(
        f.run(&["/c", "attrib +s source & copy /y link target"])
            .status
            .success()
    );
    let flags = xattr::get(f.0.join("target"), "user.DOSATTRIB")
        .unwrap()
        .unwrap();
    assert_eq!(flags[12] & 0x24, 0x24);
}

#[test]
fn robocopy_reuses_workers_across_different_directory_sizes() {
    let f = Fixture::new();
    let groups = [("a", 2), ("b", 1), ("c", 9), ("d", 3)];
    for (name, count) in groups {
        std::fs::create_dir_all(f.0.join("src").join(name)).unwrap();
        for i in 0..count {
            let file = format!("{name}/{i}.txt");
            f.write(&format!("src/{file}"), &file);
        }
    }
    for status in [1, 0] {
        let result = f.run(&["/c", "robocopy src dst /e /mt:4 /r:0 /w:0"]);
        assert_eq!(result.status.code(), Some(status), "{result:?}");
        for (name, count) in groups {
            for i in 0..count {
                let file = format!("{name}/{i}.txt");
                assert_eq!(
                    std::fs::read_to_string(f.0.join("dst").join(&file)).unwrap(),
                    file
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn cross_device_directory_move_publishes_only_a_complete_tree() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    use std::os::unix::net::UnixListener;
    let f = Fixture::new();
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
        return;
    };
    if f.0.metadata().unwrap().dev() == other.path().metadata().unwrap().dev() {
        return;
    }
    let source = f.0.join("source");
    let target = other.path().join("source");
    let command = format!("move /y source \"{}\"", other.path().display());
    fs::create_dir_all(source.join("sub/empty")).unwrap();
    f.write("source/sub/data", "payload");
    f.write("outside", "keep");
    let data = source.join("sub/data");
    fs::set_permissions(&data, fs::Permissions::from_mode(0o640)).unwrap();
    fs::hard_link(&data, source.join("second")).unwrap();
    symlink(f.0.join("outside"), source.join("outside")).unwrap();
    symlink("missing", source.join("dangling")).unwrap();

    let socket = UnixListener::bind(source.join("socket")).unwrap();
    let failed = f.run(&["/c", &command]);
    assert!(!failed.status.success());
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    assert!(data.exists());
    drop(socket);
    fs::remove_file(source.join("socket")).unwrap();

    fs::create_dir(&target).unwrap();
    assert!(!f.run(&["/c", &command]).status.success());
    assert!(data.exists());
    fs::remove_dir(&target).unwrap();

    let modified = source.metadata().unwrap().modified().unwrap();
    let result = f.run(&["/c", &command]);
    assert!(result.status.success(), "{result:?}");
    assert!(!source.exists());
    assert!(target.join("sub/empty").is_dir());
    assert_eq!(target.metadata().unwrap().modified().unwrap(), modified);
    let copied = target.join("sub/data");
    assert_eq!(fs::read(&copied).unwrap(), b"payload");
    assert_eq!(copied.metadata().unwrap().mode() & 0o777, 0o640);
    assert_eq!(
        copied.metadata().unwrap().ino(),
        target.join("second").metadata().unwrap().ino()
    );
    assert_eq!(
        fs::read_link(target.join("outside")).unwrap(),
        f.0.join("outside")
    );
    assert_eq!(fs::read(f.0.join("outside")).unwrap(), b"keep");
    assert!(target.join("dangling").is_symlink());
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 1);
}
