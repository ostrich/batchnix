use super::support::*;
use std::{fs, path::Path};

#[test]
fn mklink_hard_link_uses_the_shell_working_directory() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("inner")).unwrap();
    root.write("source", "before");
    root.write(
        "test.cmd",
        "@echo off\r\ncd inner\r\nmklink /h hard ..\\source\r\n",
    );
    expect(
        &root.run(&["test.cmd"]),
        0,
        "Hardlink created for hard <<===>> ..\\source\n",
    );
    fs::write(root.0.join("inner/hard"), "through hard link").unwrap();
    assert_eq!(
        fs::read_to_string(root.0.join("source")).unwrap(),
        "through hard link"
    );
    let duplicate = root.run(&["/C", r"mklink /h inner\hard source"]);
    assert_eq!(duplicate.status.code(), Some(1));
    assert!(text(&duplicate.stderr).contains("already exists"));
    assert_eq!(
        fs::read_to_string(root.0.join("inner/hard")).unwrap(),
        "through hard link"
    );
}

#[test]
fn mklink_junction_resolves_target_from_working_directory_and_rd_removes_the_entry() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("sub")).unwrap();
    fs::create_dir(root.0.join("target")).unwrap();
    root.write("target/file", "content");
    expect(
        &root.run(&["/C", r"mklink /j sub\junction target"]),
        0,
        "Junction created for sub\\junction <<===>> target\n",
    );
    let link = root.0.join("sub/junction");
    assert!(link.read_link().unwrap().is_absolute());
    assert_eq!(fs::read_to_string(link.join("file")).unwrap(), "content");
    expect(&root.run(&["/C", r"rd /s /q sub\junction"]), 0, "");
    assert!(link.symlink_metadata().is_err());
    assert_eq!(
        fs::read_to_string(root.0.join("target/file")).unwrap(),
        "content"
    );
}

#[test]
fn mklink_relative_and_dangling_symbolic_links_keep_the_target_spelling() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("sub")).unwrap();
    let output = root.run(&["/C", r#"mklink "sub\file link" "..\future path""#]);
    #[cfg(windows)]
    if text(&output.stderr).contains("A required privilege is not held by the client") {
        return;
    }
    expect(
        &output,
        0,
        "symbolic link created for sub\\file link <<===>> ..\\future path\n",
    );
    let link = root.0.join("sub/file link");
    assert_eq!(link.read_link().unwrap(), Path::new("../future path"));
    assert!(!link.exists());
    let duplicate = root.run(&["/C", r#"mklink "sub\file link" different"#]);
    assert_eq!(duplicate.status.code(), Some(1));
    assert!(text(&duplicate.stderr).contains("already exists"));
    expect(
        &root.run(&["/C", r#"mklink /h "sub\hard link" "sub\file link""#]),
        0,
        "Hardlink created for sub\\hard link <<===>> sub\\file link\n",
    );
    let hard = root.0.join("sub/hard link");
    assert_eq!(hard.read_link().unwrap(), Path::new("../future path"));
    assert!(!hard.exists());
    root.write("future path", "arrived");
    assert_eq!(fs::read_to_string(&link).unwrap(), "arrived");
    assert_eq!(fs::read_to_string(hard).unwrap(), "arrived");
    #[cfg(windows)]
    {
        let target = fs::canonicalize(root.0.join("future path")).unwrap();
        let link = fs::canonicalize(&root.0).unwrap().join("verbatim link");
        assert!(target.to_string_lossy().starts_with(r"\\?\"));
        let command = format!(r#"mklink "{}" "{}""#, link.display(), target.display());
        let output = root.run(&["/C", &command]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(link).unwrap(), "arrived");
    }
    expect(
        &root.run(&["/C", r"mklink /d sub\dirlink ..\sub"]),
        0,
        "symbolic link created for sub\\dirlink <<===>> ..\\sub\n",
    );
    assert_eq!(
        root.0.join("sub/dirlink").read_link().unwrap(),
        Path::new("../sub")
    );
    expect(&root.run(&["/C", r"rd /s /q sub\dirlink"]), 0, "");
    assert!(link.exists());
}

#[cfg(unix)]
#[test]
fn attrib_unix_maps_modes_and_persists_flags_without_renaming() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let root = Fixture::new();
    fs::create_dir(root.0.join("dir")).unwrap();
    root.write("file", "payload");
    root.write(".dot", "still a dotfile");
    let file = root.0.join("file");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o754)).unwrap();
    expect(&root.run(&["/C", "attrib +h +a +r file"]), 0, "");
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o554);
    expect(&root.run(&["/C", "dir /b /a:h"]), 0, "file\n");
    assert!(text(&root.run(&["/C", "attrib file"]).stdout).starts_with("A   HR"));
    expect(&root.run(&["/C", "attrib +h +i file"]), 0, "");
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o554);
    expect(&root.run(&["/C", "attrib -h -r file"]), 0, "");
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o754);

    let dir = root.0.join("dir");
    let dir_mode = dir.metadata().unwrap().permissions().mode();
    expect(&root.run(&["/C", "attrib +r dir"]), 0, "");
    assert_eq!(dir.metadata().unwrap().permissions().mode(), dir_mode);
    assert!(text(&root.run(&["/C", "attrib dir"]).stdout).starts_with("     R"));

    expect(&root.run(&["/C", "attrib -h .dot"]), 0, "");
    assert!(text(&root.run(&["/C", "attrib .dot"]).stdout).starts_with("      "));
    assert_eq!(
        fs::read_to_string(root.0.join(".dot")).unwrap(),
        "still a dotfile"
    );

    symlink("file", root.0.join("link")).unwrap();
    let output = root.run(&["/C", "attrib +r link /l"]);
    assert!(!output.stdout.is_empty());
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o754);
    expect(&root.run(&["/C", "attrib +r link"]), 0, "");
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o554);
    expect(&root.run(&["/C", "attrib -r link"]), 0, "");

    symlink(".", dir.join("cycle")).unwrap();
    let output = root.run(&["/C", "attrib /s file"]);
    assert!(output.status.success());
    assert_eq!(text(&output.stdout).lines().count(), 1);
}

#[cfg(unix)]
#[test]
fn attrib_recursive_updates_writable_siblings_of_an_unreadable_directory() {
    use std::os::unix::fs::PermissionsExt;

    let root = Fixture::new();
    let blocked = root.0.join("a-blocked");
    fs::create_dir(&blocked).unwrap();
    fs::create_dir(root.0.join("b-writable")).unwrap();
    root.write("a-blocked/file.txt", "leave alone");
    root.write("b-writable/file.txt", "set read-only");

    let original_permissions = blocked.metadata().unwrap().permissions();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
    let output = blocked
        .read_dir()
        .is_err()
        .then(|| root.run(&["/C", "attrib +R /S file.txt"]));
    fs::set_permissions(&blocked, original_permissions).unwrap();
    if let Some(output) = output {
        let shown = blocked.canonicalize().unwrap();
        expect(
            &output,
            0,
            &format!("Access denied - {}\n", shown.display()),
        );
        assert_ne!(
            root.0
                .join("a-blocked/file.txt")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o200,
            0
        );
        assert_eq!(
            root.0
                .join("b-writable/file.txt")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o200,
            0
        );
    }
}

#[cfg(unix)]
#[test]
fn attrib_shares_samba_flags_without_replacing_file_times() -> std::io::Result<()> {
    let root = Fixture::new();
    root.write("file", "payload");
    let path = root.0.join("file");
    // Samba v5 with a valid creation time and an R bit on a writable file.
    let mut record = [
        0, 0, 5, 0, 5, 0, 0, 0, 0x11, 0, 0, 0, 1, 0, 0, 0, 0xa2, 0x41, 0xaa, 0x25, 0x9b, 0x8d,
        0xdd, 1,
    ];
    xattr::set(&path, "user.DOSATTRIB", &record)?;
    assert!(text(&root.run(&["/C", "attrib file"]).stdout).starts_with("     R"));
    expect(&root.run(&["/C", "attrib -r +h +a file"]), 0, "");
    record[12] = 0x22;
    assert_eq!(xattr::get(&path, "user.DOSATTRIB")?.unwrap(), record);
    assert_eq!(xattr::get(&path, "user.batchnix.extra")?, None);
    expect(&root.run(&["/C", "attrib +h +i file"]), 0, "");
    assert_eq!(xattr::get(&path, "user.DOSATTRIB")?.unwrap(), record);
    assert_eq!(
        xattr::get(&path, "user.batchnix.extra")?.unwrap(),
        0x2000u32.to_le_bytes()
    );
    // An SMB client clears H while Batchnix's indexing preference remains.
    record[12] = 0x20;
    xattr::set(&path, "user.DOSATTRIB", &record)?;
    let output = root.run(&["/C", "attrib file"]);
    let flags = &text(&output.stdout)[..20];
    assert!(flags.contains('I') && !flags.contains('H'));
    expect(&root.run(&["/C", "attrib -i file"]), 0, "");
    assert_eq!(xattr::get(&path, "user.batchnix.extra")?, None);
    Ok(())
}

#[cfg(unix)]
#[test]
fn attrib_writes_samba_v5_and_preserves_unknown_formats() -> std::io::Result<()> {
    let root = Fixture::new();
    root.write("file", "payload");
    let path = root.0.join("file");
    expect(&root.run(&["/C", "attrib +a +s +h file"]), 0, "");
    let expected = [
        0, 0, 5, 0, 5, 0, 0, 0, 1, 0, 0, 0, 0x26, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    assert_eq!(xattr::get(&path, "user.DOSATTRIB")?.unwrap(), expected);
    assert_eq!(xattr::get(&path, "user.batchnix.extra")?, None);

    for unknown in [&expected[..15], &[0, 0, 6, 0, 6, 0, 0, 0], &[0; 24]] {
        xattr::set(&path, "user.DOSATTRIB", unknown)?;
        let result = root.run(&["/C", "attrib +a file"]);
        assert!(text(&result.stdout).contains("malformed Samba"));
        assert_eq!(xattr::get(&path, "user.DOSATTRIB")?.unwrap(), unknown);
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn samba_readonly_protects_writable_files_and_xcopy_honors_k() -> std::io::Result<()> {
    let root = Fixture::new();
    root.write("target", "old");
    root.write("source", "new");
    let path = root.0.join("target");
    // A v4 record with valid attributes, itime and creation time.
    let mut record = [
        0, 0, 4, 0, 4, 0, 0, 0, 0x51, 0, 0, 0, 1, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 1, 8, 9, 10, 11,
        12, 13, 14, 1,
    ];
    xattr::set(&path, "user.DOSATTRIB", &record)?;
    for command in [
        "copy /y source target",
        "copy /y source+source target",
        "move /y source target",
        "xcopy source target /y",
    ] {
        let result = root.run(&["/C", command]);
        assert!(!result.status.success(), "{command}: {result:?}");
        assert_eq!(fs::read(&path)?, b"old");
    }
    for (switch, name, expected) in [("/k", "preserved", 1), ("", "normal", 0)] {
        root.write(name, "");
        let result = root.run(&["/C", &format!("xcopy target {name} /y {switch}")]);
        assert!(result.status.success(), "{result:?}");
        let data = xattr::get(root.0.join(name), "user.DOSATTRIB")?.unwrap();
        assert_eq!(data[12] & 1, expected);
    }
    expect(&root.run(&["/C", "attrib -r +a target"]), 0, "");
    record[12] = 0x20;
    assert_eq!(xattr::get(&path, "user.DOSATTRIB")?.unwrap(), record);
    Ok(())
}
