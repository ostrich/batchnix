//! Batchnix safety guarantees around destructive ROBOCOPY operations.

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Output};

fn run(root: &Path, line: &str) -> io::Result<Output> {
    Command::new(super::support::binary())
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

#[test]
fn malformed_destructive_switches_are_rejected_before_side_effects() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::create_dir(root.path().join("dst"))?;
    fs::write(root.path().join("src/source"), b"source")?;
    fs::write(root.path().join("dst/keep"), b"keep")?;

    for switch in ["/MIR:typo", "/PURGE:", "/MOVE:typo", "/MOV:typo"] {
        let output = run(
            root.path(),
            &format!("robocopy src dst {switch} /LOG:run.log"),
        )?;
        assert_eq!(output.status.code(), Some(16), "{switch}: {output:?}");
        assert_eq!(fs::read(root.path().join("src/source"))?, b"source");
        assert_eq!(fs::read(root.path().join("dst/keep"))?, b"keep");
        assert!(!root.path().join("dst/source").exists());
        assert!(!root.path().join("run.log").exists());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn link_creation_respects_metadata_and_empty_file_modes() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(root.path().join("target"), b"payload")?;
    std::os::unix::fs::symlink("../target", root.path().join("src/link"))?;

    let output = run(root.path(), "robocopy src metadata /SL /COPY:T /R:0 /W:0")?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(fs::symlink_metadata(root.path().join("metadata/link")).is_err());
    let output = run(root.path(), "robocopy src empty /SL /CREATE /R:0 /W:0")?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let placeholder = fs::symlink_metadata(root.path().join("empty/link"))?;
    assert!(placeholder.is_file());
    assert_eq!(placeholder.len(), 0);
    Ok(())
}

#[cfg(windows)]
#[test]
fn redirected_unicode_uses_the_active_output_code_page() -> io::Result<()> {
    use windows_sys::Win32::System::Console::GetConsoleOutputCP;

    // SAFETY: This query takes no pointers or handles.
    let page = unsafe { GetConsoleOutputCP() };
    let expected: &[u8] = match page {
        437 => b"r\x82sum\x82?.txt",
        1252 => b"r\xe9sum\xe9\x80.txt",
        65001 => "résumé€.txt".as_bytes(),
        _ => return Ok(()),
    };
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::write(root.path().join("src/résumé€.txt"), b"source")?;
    let output = run(
        root.path(),
        "robocopy src dst /UNICODE /NJH /NJS /NDL /NP /R:0 /W:0",
    )?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.starts_with(b"\xff\xfe\n"), "{output:?}");
    assert!(
        output
            .stdout
            .windows(expected.len() + 1)
            .any(|row| { row.last() == Some(&b'\n') && row.starts_with(expected) }),
        "code page {page}: {output:?}"
    );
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

#[cfg(windows)]
#[test]
fn move_preserves_both_files_when_the_destination_is_locked() -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::create_dir(root.path().join("dst"))?;
    let source = root.path().join("src/file.bin");
    let destination = root.path().join("dst/file.bin");
    fs::write(&source, b"replacement source")?;
    fs::write(&destination, b"existing destination")?;

    // Permit readers and deny replacing or writing the destination.
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&destination)?;
    let output = run(root.path(), "robocopy src dst /MOVE /E /R:0 /W:0")?;
    drop(lock);

    assert_eq!(output.status.code(), Some(8), "{output:?}");
    assert_eq!(fs::read(source)?, b"replacement source");
    assert_eq!(fs::read(destination)?, b"existing destination");
    Ok(())
}

#[cfg(windows)]
#[test]
fn mirror_preserves_unreadable_branch_and_copies_accessible_sibling() -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY,
    };

    let root = tempfile::tempdir()?;
    let source = root.path().join("src/denied");
    let destination = root.path().join("dst/denied");
    fs::create_dir_all(&source)?;
    fs::create_dir_all(&destination)?;
    fs::write(source.join("new.bin"), b"source")?;
    fs::create_dir(root.path().join("src/accessible"))?;
    fs::write(root.path().join("src/accessible/copy.bin"), b"copy")?;
    let keep = destination.join("keep.bin");
    fs::write(&keep, b"existing destination")?;

    let lock = fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&source)?;
    let listing = fs::read_dir(&source);
    assert!(
        listing.is_err(),
        "The test handle did not block enumeration"
    );
    let output = run(root.path(), "robocopy src dst /MIR /R:0 /W:0")?;
    drop(lock);

    assert_eq!(output.status.code(), Some(9), "{output:?}");
    assert_eq!(fs::read(keep)?, b"existing destination");
    assert!(!destination.join("new.bin").exists());
    assert_eq!(
        fs::read(root.path().join("dst/accessible/copy.bin"))?,
        b"copy"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn mirror_keeps_source_when_a_blocking_directory_cannot_be_removed() -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    fs::create_dir_all(root.path().join("dst/block"))?;
    let source = root.path().join("src/block");
    let locked = root.path().join("dst/block/keep");
    fs::write(&source, b"replacement")?;
    fs::write(&locked, b"locked data")?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&locked)?;

    let output = run(root.path(), "robocopy src dst /MIR /MOVE /R:0 /W:0")?;
    drop(lock);

    assert_eq!(output.status.code(), Some(10), "{output:?}");
    assert_eq!(fs::read(source)?, b"replacement");
    assert_eq!(fs::read(locked)?, b"locked data");
    Ok(())
}

#[cfg(unix)]
#[test]
fn mirror_preserves_a_link_acting_as_a_type_blocker() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    for name in ["src", "dst", "unrelated"] {
        fs::create_dir(root.path().join(name))?;
    }
    fs::write(root.path().join("src/block"), b"replacement")?;
    fs::write(root.path().join("unrelated/keep"), b"unrelated data")?;
    std::os::unix::fs::symlink("../unrelated", root.path().join("dst/block"))?;

    let output = run(root.path(), "robocopy src dst /MIR /R:0 /W:0")?;
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(
        fs::read_link(root.path().join("dst/block"))?,
        Path::new("../unrelated")
    );
    assert_eq!(
        fs::read(root.path().join("unrelated/keep"))?,
        b"unrelated data"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn directory_eas_are_independent_of_dos_flags() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let source = root.path().join("src");
    fs::create_dir(&source)?;
    xattr::set(&source, "user.test", b"payload")?;
    let result = run(root.path(), "attrib +s +i src")?;
    assert!(result.stdout.is_empty());
    for name in ["user.DOSATTRIB", "user.batchnix.extra"] {
        assert!(xattr::get(&source, name)?.is_some());
    }
    let output = run(root.path(), "robocopy src dst /e /dcopy:e")?;
    assert!(output.status.code().unwrap() < 8, "{output:?}");
    let target = root.path().join("dst");
    assert_eq!(xattr::get(&target, "user.test")?, Some(b"payload".to_vec()));
    for name in ["user.DOSATTRIB", "user.batchnix.extra"] {
        assert_eq!(xattr::get(&target, name)?, None);
    }
    Ok(())
}

#[test]
fn scheduled_transfers_validate_before_copying_and_delay_between_buffers() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("src"))?;
    let data = vec![1; 131073];
    fs::write(root.path().join("src/file"), &data)?;
    for invalid in ["/ipg:1 /mt", "/ipg:-1", "/rh:2460-0000"] {
        assert_eq!(
            run(root.path(), &format!("robocopy src dst {invalid}"))?
                .status
                .code(),
            Some(16)
        );
        assert!(!root.path().join("dst").exists());
    }
    let start = std::time::Instant::now();
    let output = run(
        root.path(),
        "robocopy src dst /ipg:10 /rh:0000-2359 /pf /r:0",
    )?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(start.elapsed() >= std::time::Duration::from_millis(20));
    assert_eq!(fs::read(root.path().join("dst/file"))?, data);
    Ok(())
}

#[cfg(unix)]
#[test]
fn fat_reserves_short_names_and_matches_original_masks() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir_all(root.path().join("src/long directory"))?;
    for name in [
        "LONGNA~1.TXT",
        "Long name here.txt",
        "Long name two.txt",
        "long directory/a.txt",
        "skip.bin",
    ] {
        fs::write(root.path().join("src").join(name), name)?;
    }
    let copy = || run(root.path(), "robocopy src dst *.txt /fat /e /r:0");
    assert_eq!(copy()?.status.code(), Some(1));
    for (target, source) in [
        ("LONGNA~1.TXT", "LONGNA~1.TXT"),
        ("LONGNA~2.TXT", "Long name here.txt"),
        ("LONGNA~3.TXT", "Long name two.txt"),
        ("LONGDI~1/a.txt", "long directory/a.txt"),
    ] {
        assert_eq!(
            fs::read_to_string(root.path().join("dst").join(target))?,
            source
        );
    }
    assert!(!root.path().join("dst/skip.bin").exists());
    assert_eq!(copy()?.status.code(), Some(0));
    Ok(())
}

#[cfg(unix)]
#[test]
fn short_path_mode_rejects_long_sources_before_mirroring() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir_all(
        root.path()
            .join("src")
            .join("a".repeat(120))
            .join("b".repeat(130)),
    )?;
    fs::create_dir(root.path().join("dst"))?;
    fs::write(root.path().join("dst/keep"), "keep")?;
    assert_eq!(
        run(root.path(), "robocopy src dst /mir /256")?
            .status
            .code(),
        Some(16)
    );
    assert!(root.path().join("dst/keep").exists());
    Ok(())
}

#[test]
fn malformed_dry_runs_never_mutate_either_tree() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir(root.join("src"))?;
    fs::create_dir_all(root.join("dst/extra"))?;
    fs::write(root.join("src/new.txt"), b"source")?;
    fs::write(root.join("dst/extra/keep.txt"), b"keep")?;
    fs::write(root.join("bad.rcj"), b"/L/R:0\r\n")?;
    for command in [
        "robocopy src dst *.* /L/R:0 /MIR",
        "robocopy src dst /l/unknown /mir",
        "robocopy src dst *.txt /L/W:1 /MOVE",
        "robocopy src dst /XD ignored /L/R:0 /PURGE",
        "robocopy src dst /XF skip.txt /L//NJH /MIR",
        "robocopy src dst /JOB:bad.rcj /MIR",
        "robocopy/L/R:0 src dst /MIR",
        "robocopy src dst /MIR /L/R:0 /LOG:out.log /SAVE:out",
    ] {
        let result = run(root, command)?;
        assert!(root.join("dst/extra/keep.txt").is_file(), "{command}");
        assert_eq!(fs::read(root.join("dst/extra/keep.txt"))?, b"keep");
        assert_eq!(fs::read(root.join("src/new.txt"))?, b"source");
        assert!(!root.join("dst/new.txt").exists(), "{command}");
        assert!(!root.join("out.log").exists());
        assert!(!root.join("out.rcj").exists());
        assert_eq!(result.status.code(), Some(16), "{command}: {result:?}");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn compact_robocopy_keeps_absolute_operands_and_log_values() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    // macOS can put the temporary directory under a symlink. ROBOCOPY
    // refuses linked destination ancestors independently of switch parsing.
    let root = &temp.path().canonicalize()?;
    let src = root.join("source files");
    let dst = root.join("new folder");
    let log = root.join("copy log");
    fs::create_dir(&src)?;
    fs::write(src.join("new.txt"), b"source")?;
    let command = format!(
        r#"robocopy/L "{}" "{}" *.txt /R:0 /LOG:"{}""#,
        src.display(),
        dst.display(),
        log.display()
    );
    let result = run(root, &command)?;
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(!dst.exists());
    assert!(fs::read_to_string(log)?.contains("new.txt"));
    Ok(())
}

#[test]
fn parent_move_rejects_collisions_and_destructive_overlaps_before_copying() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir_all(root.join("work/stage/sub"))?;
    fs::write(root.join("work/stage/first.txt"), b"new")?;
    fs::write(root.join("work/keep.txt"), b"user")?;

    let reject = |command: &str| -> io::Result<()> {
        let result = run(root, command)?;
        assert_eq!(result.status.code(), Some(16), "{command}: {result:?}");
        assert_eq!(fs::read(root.join("work/stage/first.txt"))?, b"new");
        assert_eq!(fs::read(root.join("work/keep.txt"))?, b"user");
        assert!(!root.join("work/first.txt").exists());
        assert!(!root.join("work/sub").exists());
        Ok(())
    };
    for command in [
        "robocopy work/stage work /E /MOVE /PURGE",
        "robocopy work/stage work /MIR /MOVE /MT:4",
        "robocopy work/stage . /E /MOVE",
        "robocopy work/stage work/stage /E /MOVE",
        "robocopy work/stage work/stage/new /E /MOVE",
    ] {
        reject(command)?;
    }
    // A case-insensitive match for the source directory would send one
    // of the workers back into the tree the others are moving out of.
    fs::create_dir(root.join("work/stage/STAGE"))?;
    fs::write(root.join("work/stage/STAGE/first.txt"), b"collision")?;
    reject("robocopy work/stage work /E /MOVE /MT:4")?;
    assert_eq!(
        fs::read(root.join("work/stage/STAGE/first.txt"))?,
        b"collision"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn parent_move_rejects_redirected_targets_before_copying() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir_all(root.join("stage/sub"))?;
    fs::write(root.join("stage/item"), b"original")?;
    std::os::unix::fs::symlink("stage", root.join("sub"))?;
    let result = run(root, "robocopy stage . /E /MOVE /MT:4")?;
    assert_eq!(result.status.code(), Some(16), "{result:?}");
    assert_eq!(fs::read(root.join("stage/item"))?, b"original");
    assert!(!root.join("item").exists());
    Ok(())
}

#[test]
fn low_space_mode_checks_options_before_purge_and_skips_dry_runs() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path();
    fs::create_dir(path.join("src"))?;
    fs::create_dir(path.join("dst"))?;
    fs::write(path.join("src/data"), b"payload")?;
    fs::write(path.join("dst/keep"), b"extra")?;
    for option in [
        "/lfsm:",
        "/lfsm:1T",
        "/lfsm:1KB",
        "/lfsm:1.5G",
        "/lfsm:-1",
        "/lfsm /mt:1",
        "/lfsm /z",
    ] {
        let result = run(path, &format!("robocopy src dst /mir /r:0 {option}"))?;
        assert_eq!(result.status.code(), Some(16), "{option} {result:?}");
        assert!(path.join("dst/keep").exists());
        assert!(!path.join("dst/data").exists());
    }
    for option in ["/lfsm", "/lfsm:100%", "/lfsm:999999G"] {
        let result = run(path, &format!("robocopy src dst /mir /l /r:0 {option}"))?;
        assert_eq!(result.status.code(), Some(3), "{option} {result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains(" /LFSM "));
        assert!(path.join("dst/keep").exists());
        assert!(!path.join("dst/data").exists());
    }
    let result = run(path, "robocopy src dst /lfsm:1K /r:0")?;
    assert_eq!(result.status.code(), Some(3), "{result:?}");
    assert_eq!(fs::read(path.join("dst/data"))?, b"payload");
    Ok(())
}

#[test]
fn killed_restartable_copy_keeps_destination_and_resumes_under_mirror() -> io::Result<()> {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };

    let root = tempfile::tempdir()?;
    let path = root.path();
    fs::create_dir(path.join("src"))?;
    fs::create_dir(path.join("dst"))?;
    let data = vec![b'X'; 1024 * 1024];
    fs::write(path.join("src/data"), &data)?;
    let destination = path.join("dst/data");
    fs::write(&destination, b"original")?;
    let dry_run = run(path, "robocopy src dst /Z /L /R:0")?;
    assert_eq!(dry_run.status.code(), Some(1), "{dry_run:?}");
    assert_eq!(fs::read_dir(path.join("dst"))?.count(), 1);

    let mut child = Command::new(super::support::binary())
        .current_dir(path)
        .args(["/c", "robocopy src dst /Z /IPG:250 /R:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Kill during a gap between buffers. The wait is bounded even when the
    // copy fails before creating its checkpoint.
    let deadline = Instant::now() + Duration::from_secs(10);
    let partial = loop {
        if child.try_wait()?.is_some() || Instant::now() >= deadline {
            break None;
        }
        if let Some(entry) = fs::read_dir(path.join("dst"))?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().starts_with(".batchnix-z-"))
            && let Ok(mut files) = fs::read_dir(entry.path())
            && let Some(Ok(file)) = files.next()
            // Windows directory entries can cache a zero size while
            // the writer is open. Query the live handle instead.
            && fs::File::open(file.path()).and_then(|handle| handle.metadata())
                .is_ok_and(|info| info.len() > 0 && info.len() < data.len() as u64)
        {
            break Some(file.path());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let _ = child.kill();
    let output = child.wait_with_output()?;
    let partial = partial.unwrap_or_else(|| panic!("no partial data appeared: {output:?}"));
    assert_eq!(fs::read(&destination)?, b"original");
    assert_eq!(fs::read(path.join("src/data"))?, data);
    #[cfg(unix)]
    let identity = std::os::unix::fs::MetadataExt::ino(&partial.metadata()?);
    let result = run(path, "robocopy src dst /Z /MIR /MOV /MT:2 /R:0")?;
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(fs::read(&destination)?, data);
    #[cfg(unix)]
    assert_eq!(
        identity,
        std::os::unix::fs::MetadataExt::ino(&destination.metadata()?)
    );
    assert!(!partial.exists());
    assert!(!path.join("src/data").exists());
    assert_eq!(fs::read_dir(path.join("dst"))?.count(), 1);
    Ok(())
}

#[test]
fn restartable_parallel_copy_stages_each_file_independently() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path();
    fs::create_dir(path.join("src"))?;
    for index in 0..12 {
        fs::write(
            path.join(format!("src/item{index}")),
            vec![index; usize::from(index) * 16384],
        )?;
    }
    #[cfg(windows)]
    fs::write(path.join("src/item3:details"), b"alternate stream")?;
    let result = run(path, "robocopy src dst /Z /MT:4 /R:0 /MOV")?;
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(fs::read_dir(path.join("src"))?.count(), 0);
    assert_eq!(fs::read_dir(path.join("dst"))?.count(), 12);
    for index in 0..12 {
        assert_eq!(
            fs::read(path.join(format!("dst/item{index}")))?,
            vec![index; usize::from(index) * 16384]
        );
    }
    #[cfg(windows)]
    assert_eq!(
        fs::read(path.join("dst/item3:details"))?,
        b"alternate stream"
    );
    Ok(())
}
