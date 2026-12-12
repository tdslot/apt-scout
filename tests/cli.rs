//! The binary itself, as a subprocess: the answers that exit before a run starts. Those are the
//! only ones that can be checked this way on any machine — `--version` and `--help` read no file,
//! open no socket and never look at the uid, so they answer the same for every user. What a case
//! here establishes is that answer from outside the process: the child runs under the uid of whoever
//! runs the tests, and no case compares uids or drops privileges, so "any uid" is a property of the
//! answer's own code path and not something this file demonstrates. That is also why no case here
//! needs the write matrix, which is where a uid would decide something.

use std::process::{Command, Output};

/// The package version, read the way the crate reads it, so this test states what `Cargo.toml`
/// states and carries no second copy of the number.
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_apt-scout"))
        .args(args)
        .output()
        .expect("the apt-scout binary starts")
}

/// The one line `--version` prints, and the whole of what it prints.
fn expected() -> String {
    format!("apt-scout {VERSION}\n")
}

fn assert_version(output: &Output, argv: &str) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "{argv} exits 0: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = std::str::from_utf8(&output.stdout).expect("stdout is UTF-8");
    assert_eq!(stdout, expected(), "{argv}");
    assert_eq!(
        stdout.lines().count(),
        1,
        "{argv} prints one line: {stdout}"
    );
    assert!(output.stderr.is_empty(), "{argv} prints nothing on stderr");
}

#[test]
fn version_prints_the_crate_version_as_one_line_and_exits_zero() {
    assert_version(&run(&["--version"]), "--version");
}

#[test]
fn the_short_version_is_the_same_line() {
    assert_version(&run(&["-V"]), "-V");
}

/// The interaction rule is `--help`'s, unchanged: the argument that answers exits the process where
/// the loop meets it, so the first of `--help` and `--version` a run was given wins, and a usage
/// error before either still wins over both (docs/spec/cli.md).
#[test]
fn the_first_of_help_and_version_wins_and_an_earlier_error_beats_both() {
    // Version first: the version, not the help text, whatever follows it.
    let version_first = run(&["--version", "--help"]);
    assert_version(&version_first, "--version --help");

    // Help first: the help text, and no version line in it.
    let help_first = run(&["--help", "--version"]);
    assert_eq!(help_first.status.code(), Some(0), "--help exits 0");
    let help = String::from_utf8(help_first.stdout).expect("stdout is UTF-8");
    assert!(help.contains("USAGE"), "--help prints the text:\n{help}");
    assert!(
        !help.contains(&expected()),
        "--help never prints the version line"
    );

    // A usage error before either is still an error, exit 2, and neither answer is printed.
    let refused = run(&["--bogus", "--version"]);
    assert_eq!(refused.status.code(), Some(2), "--bogus exits 2");
    assert_eq!(
        String::from_utf8_lossy(&refused.stderr),
        "error: unknown option '--bogus'; try --help\n"
    );
    assert!(refused.stdout.is_empty(), "nothing is printed on stdout");
}
/// `--tui` needs a terminal on standard output: with the output piped, as every case in this
/// file pipes it, the run is a usage error and says why, so a script never gets a blank screen.
#[test]
fn tui_without_a_terminal_is_a_usage_error_that_names_the_terminal() {
    let output = run(&["--tui"]);
    assert_eq!(output.status.code(), Some(2), "--tui with a pipe exits 2");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--tui needs a terminal on standard output"),
        "{stderr}"
    );
    assert!(
        output.stdout.is_empty(),
        "a usage error prints nothing on stdout"
    );
}
/// `--tui` is implemented, so it appears in the help text a run prints: a flag a person cannot
/// discover is not implemented from their side of the terminal.
#[test]
fn help_names_the_two_long_only_flags() {
    let output = run(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    // The space matters: "--tui-x" contains "--tui" and would pass a bare substring test.
    for flag in ["--tui ", "--no-color "] {
        assert!(
            stdout.contains(flag),
            "{flag} is missing from --help: {stdout}"
        );
    }
}

/// A run that pre-answered a question the TUI asks is refused before the terminal opens: `--yes`
/// skips the confirmation, and `--restore` replaces the pipeline the ranking comes from. Each has its
/// own sentence (docs/spec/cli.md, CLI-23 and CLI-24).
#[test]
fn tui_and_yes_or_restore_are_usage_errors() {
    let cases = [
        ("--yes", "--tui and --yes cannot be combined"),
        ("--restore", "--tui cannot be combined with --restore"),
    ];
    for (flag, expected) in cases {
        let output = run(&["--tui", flag]);
        assert_eq!(
            output.status.code(),
            Some(2),
            "--tui {flag} must be a usage error"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "{flag}: {stderr}");
    }
}
/// The TUI draws the ranked table, so it cannot also be the `--list` preview: the pair is
/// refused rather than silently dropping one of the two.
#[test]
fn tui_and_list_together_are_a_usage_error() {
    let output = run(&["--tui", "--list"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--tui and --list cannot be combined"),
        "{stderr}"
    );
}
