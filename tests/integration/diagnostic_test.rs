//! Standalone diagnostic rendering at the CLI boundary.
//!
//! These tests exercise the real binary because width and colour are decided
//! from process-global TTY state. Piped stdio covers the non-TTY path; a PTY
//! covers the interactive path that previously shipped `helpsee` and dropped
//! actionable guidance at the terminal edge.

use std::process::Command;

use super::support::Pty;

const HELP: &str = "run `wright --help` for the full command reference";

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_wright"))
        .args(args)
        .output()
        .expect("spawn wright")
}

#[test]
fn clap_errors_pad_the_help_label_under_forced_colour() {
    let out = run(&["--color=always", "list", "--bogus"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("\u{1b}[2mhelp      \u{1b}[0m"),
        "help label must be padded before styling: {stderr:?}"
    );
    assert!(
        !stderr.contains("helpsee"),
        "label and value must not merge: {stderr:?}"
    );
}

#[test]
fn clap_errors_omit_ansi_under_forced_never() {
    let out = run(&["--color=never", "list", "--bogus"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains('\u{1b}'), "colour leaked: {stderr:?}");
    assert!(
        stderr.contains("help      run `wright --help`"),
        "help row missing: {stderr:?}"
    );
}

#[test]
fn pty_wraps_actionable_rows_without_losing_or_overflowing() {
    let mut pty = Pty::open(40, 24);
    let mut command = Command::new(env!("CARGO_BIN_EXE_wright"));
    command
        .args(["--color=always", "list", "--bogus"])
        .stdin(pty.stdio())
        .stdout(pty.stdio())
        .stderr(pty.stdio());

    let mut child = command.spawn().expect("spawn wright in a pty");
    // Drop the Command's stdio dups as well: otherwise the parent keeps slave
    // fds open and the master read never reaches EOF.
    drop(command);
    pty.close_slave();

    let raw = pty.read_all();
    assert_eq!(child.wait().expect("wait for wright").code(), Some(2));

    let text = String::from_utf8_lossy(&raw);
    let plain = wright::util::term::strip_ansi(&text);
    for line in plain.lines() {
        let line = line.trim_end_matches('\r');
        assert!(
            wright::util::term::visible_width(line) <= 40,
            "row exceeds the 40-column PTY: {line:?}"
        );
    }

    let normalized = plain.lines().map(str::trim).collect::<Vec<_>>().join(" ");
    assert!(
        normalized.contains(HELP),
        "wrapped help lost text: {plain:?}"
    );
    assert!(
        plain.contains("help      "),
        "help row missing from PTY output: {plain:?}"
    );
}
