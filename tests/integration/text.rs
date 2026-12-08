use super::support::*;
use std::fs;

#[test]
fn fc_text_keeps_windows_context_and_limits() {
    for (left, right, flags, expected) in [
        (
            "one\r\nold\r\ntail\r\nlast\r\n",
            "one\r\nnew\r\ntail\r\nlast\r\n",
            "/n",
            "***** a.txt\n    1:  one\n    2:  old\n    3:  tail\n***** B.TXT\n    1:  one\n    2:  new\n    3:  tail\n",
        ),
        (
            "x\r\n",
            "x\r\ny\r\nz\r\nw\r\n",
            "/a /n /lb2",
            "Resync Failed.  Files are too different.\n***** a.txt\n***** B.TXT\n    2:  y\n    3:  z\n",
        ),
        (
            "same\r\nred\r\nlast\r\nx\r\n",
            "same\r\nblue\r\nlast\r\nx\r\n",
            "/lb2 /n",
            "Resync Failed.  Files are too different.\n***** a.txt\n    1:  same\n    2:  red\n***** B.TXT\n    1:  same\n    2:  blue\n",
        ),
        (
            "A\tZ\r\n",
            "B\tZ\r\n",
            "/n",
            "***** a.txt\n    1:  A       Z\n***** B.TXT\n    1:  B       Z\n",
        ),
    ] {
        let root = Fixture::new();
        root.write("a.txt", left);
        root.write("b.txt", right);
        expect(
            &root.run(&["/C", &format!("fc /l {flags} a.txt b.txt")]),
            1,
            &format!("Comparing files a.txt and B.TXT\n{expected}*****\n\n"),
        );
    }
}

#[test]
fn noninteractive_search_compare_and_paging() {
    let root = Fixture::new();
    root.write("alpha.txt", "abc\n");
    root.write("beta.txt", "abd\n");
    expect(&root.run(&["/C", "where /q alpha.txt"]), 0, "");
    expect(&root.run(&["/C", "where /q not_present.txt"]), 1, "");
    let output = root.run(&["/C", "fc /b alpha.txt beta.txt"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stdout).contains("00000002: 63 64"));
    expect(&root.run(&["/C", "more +0 alpha.txt"]), 0, "abc\n");
}

#[test]
fn find_and_findstr_use_windows_pattern_modes() {
    let root = Fixture::new();
    root.write("lines.txt", "  FOR x\nOTHER\n");
    for (command, status, stdout) in [
        (r#"echo abc|find "a.*""#, 1, ""),
        (r#"echo a.*|find "a.*""#, 0, "a.*\n"),
        (r#"echo aaab|findstr /r "a+b""#, 1, ""),
        (r#"echo a+b|findstr /r "a+b""#, 0, "a+b\n"),
        (r#"echo abc|findstr /c:"^a.*""#, 1, ""),
        (r#"echo abc|findstr /l /c:"^a.*""#, 1, ""),
        (r#"echo abc|findstr /r /c:"^a.*""#, 0, "abc\n"),
        (r#"findstr /b /r /c:"^ *FOR" lines.txt"#, 0, "  FOR x\n"),
    ] {
        expect(&root.run(&["/C", command]), status, stdout);
    }
}

#[test]
fn findstr_pipe_skips_unterminated_record() {
    let root = Fixture::new();
    fs::write(root.0.join("input.dat"), b"a\na").unwrap();
    let output = root.run(&["/C", "type input.dat|findstr /r a"]);
    assert_eq!(output.stdout, b"a\n");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn findstr_pattern_limits() {
    let root = Fixture::new();
    fs::write(root.0.join("input.dat"), format!("{}\r\n", "a".repeat(600))).unwrap();
    for (mode, size, error) in [
        ("/R", 255, "FINDSTR: Out of memory\n"),
        ("/R", 512, "FINDSTR: Search string too long.\n"),
        ("/L", 512, "FINDSTR: Search string too long.\n"),
    ] {
        let command = format!("findstr {mode} /C:{} input.dat", "a".repeat(size));
        let output = root.run(&["/C", &command]);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(text(&output.stderr), error);
    }
    let command = format!("findstr /R /C:{} input.dat", "[a]".repeat(16));
    let output = root.run(&["/C", &command]);
    let status = if cfg!(windows) {
        0xC000_0409_u32 as i32
    } else {
        9
    };
    assert_eq!(output.status.code(), Some(status));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

#[test]
fn findstr_whole_line_requires_a_match_at_the_start() {
    let root = Fixture::new();
    expect(&root.run(&["/C", "echo xab|findstr /r /x a.*"]), 1, "");
    expect(&root.run(&["/C", "echo abc|findstr /r /x a.*"]), 0, "abc\n");
}
