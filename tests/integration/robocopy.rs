//! Batchnix safety guarantees around destructive ROBOCOPY operations.

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Output};

fn run(root: &Path, line: &str) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_batchnix"))
        .current_dir(root)
        .args(["/C", line])
        .output()
}

#[test]
fn mirror_refuses_overlapping_roots_before_touching_trees() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir_all(root.path().join("src/dst"))?;
    fs::write(root.path().join("src/source"), b"source")?;
    fs::write(root.path().join("src/dst/keep"), b"keep")?;

    for command in [
        "robocopy src src /MIR",
        "robocopy src src/dst /MIR",
        "robocopy src/dst src /MIR",
    ] {
        let output = run(root.path(), command)?;
        assert_eq!(output.status.code(), Some(16), "{command}: {output:?}");
        assert_eq!(fs::read(root.path().join("src/source"))?, b"source");
        assert_eq!(fs::read(root.path().join("src/dst/keep"))?, b"keep");
    }
    Ok(())
}

#[test]
fn unsupported_options_abort_before_mirror_changes() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::create_dir(root.path().join("dst"))?;
    fs::write(root.path().join("dst/keep"), b"keep")?;

    let output = run(root.path(), "robocopy src dst /MIR /EFSRAW")?;
    assert_eq!(output.status.code(), Some(16), "{output:?}");
    assert_eq!(fs::read(root.path().join("dst/keep"))?, b"keep");
    Ok(())
}

#[cfg(unix)]
#[test]
fn mirror_never_follows_a_destination_symlink() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::create_dir(root.path().join("dst"))?;
    fs::create_dir(root.path().join("outside"))?;
    fs::write(root.path().join("outside/keep"), b"keep")?;
    std::os::unix::fs::symlink(root.path().join("outside"), root.path().join("dst/link"))?;

    let output = run(root.path(), "robocopy src dst /MIR /R:0 /W:0")?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(fs::read(root.path().join("outside/keep"))?, b"keep");
    assert!(!root.path().join("dst/link").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn move_keeps_the_source_when_a_transfer_fails() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    let source = root.path().join("src/socket");
    let _listener = std::os::unix::net::UnixListener::bind(&source)?;

    let output = run(root.path(), "robocopy src dst /MOV /R:0 /W:0")?;
    assert_eq!(output.status.code(), Some(8), "{output:?}");
    assert!(source.exists());
    assert!(!root.path().join("dst/socket").exists());
    Ok(())
}
