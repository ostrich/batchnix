use super::support::*;

#[test]
fn choice_default_sets_the_one_based_status() {
    let root = Fixture::new();
    expect(
        &root.run(&[
            "/C",
            "choice.exe /n /c ABC /t 0 /d C>nul & if errorlevel 3 echo(three",
        ]),
        0,
        "three\n",
    );
}

#[test]
fn timeout_requires_terminal_input() {
    let root = Fixture::new();
    let output = root.run(&["/C", "timeout /t 0"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("Input redirection"));
}
