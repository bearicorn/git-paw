//! Standing guard for the `core-terminal-output` policy: a git-paw
//! subcommand's human-readable output carries no escape sequence when stdout
//! is not a terminal, nor when `NO_COLOR` is set.
//!
//! Each command runs with stdout and stderr piped in a sandbox with its own
//! `HOME`, XDG directories and tmux socket, and must write something (so a
//! command that failed to start cannot pass by printing nothing).
//!
//! Coverage is automatic for `--help` only: every visible subcommand's help,
//! nested ones included, is enumerated from the clap definition. The commands
//! whose own output is checked are a hand-written list
//! ([`command_invocations`]) — a new non-interactive command must be added to
//! it.
//!
//! `NO_COLOR` on a pipe changes nothing (a pipe is already colourless), so the
//! `NO_COLOR` scenario is checked on a pseudo-terminal: `--help` there is
//! coloured by default (the control) and plain under `NO_COLOR=1`. Help is
//! rendered by clap through `anstream`, which owns that decision; git-paw's
//! own command output carries no colour code at all.

use std::path::Path;
use std::process::Command;

use clap::CommandFactory;
use tempfile::TempDir;

mod helpers;
use helpers::{TmuxTestEnv, setup_test_repo};

const ESC: u8 = 0x1b;

/// Variables that would make a well-behaved program emit colour into a pipe.
const COLOUR_FORCING_VARS: [&str; 3] = ["CLICOLOR_FORCE", "FORCE_COLOR", "CLICOLOR"];

/// The branch of the fixture recording `replay` reads.
const RECORDED_BRANCH: &str = "feat/recorded";

/// The fixture recording: a pane log full of the escapes a CLI writes.
const RECORDING: &str =
    "\x1b[1;32mbuilding\x1b[0m step one\r\n\x1b]0;title\x07\x1b[2Kdone \x1b[38;5;45mok\x1b[0m\r\n";

/// The argv of every visible subcommand's `--help`, nested ones included,
/// plus the root `--help`.
fn help_invocations() -> Vec<Vec<String>> {
    fn walk(cmd: &clap::Command, path: &[String], out: &mut Vec<Vec<String>>) {
        for sub in cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
            let mut sub_path = path.to_vec();
            sub_path.push(sub.get_name().to_string());
            let mut argv = sub_path.clone();
            argv.push("--help".to_string());
            out.push(argv);
            walk(sub, &sub_path, out);
        }
    }
    let mut out = vec![vec!["--help".to_string()]];
    walk(&git_paw::cli::Cli::command(), &[], &mut out);
    out
}

/// The non-interactive commands whose own output (not help) is checked. Hand
/// written: add a new non-interactive command here.
fn command_invocations() -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = [
        &["status"][..],
        &["doctor"],
        &["list-clis"],
        &["approvals"],
        // Without --color, replay strips the recording's escapes.
        &["replay", RECORDED_BRANCH],
    ]
    .iter()
    .map(|argv| argv.iter().map(ToString::to_string).collect())
    .collect();
    let has_config_check = git_paw::cli::Cli::command()
        .find_subcommand("config")
        .and_then(|c| c.find_subcommand("check"))
        .is_some();
    if has_config_check {
        out.push(vec!["config".to_string(), "check".to_string()]);
    }
    out
}

/// Writes the fixture recording into `repo`'s session logs.
fn write_recording(repo: &Path) {
    let dir = repo.join(".git-paw").join("logs").join("paw-recorded");
    std::fs::create_dir_all(&dir).expect("create log dir");
    std::fs::write(
        dir.join(format!("{}.log", RECORDED_BRANCH.replace('/', "--"))),
        RECORDING,
    )
    .expect("write recording");
}

/// Runs `git paw <argv>` piped in an isolated sandbox holding the fixture
/// recording; returns its stdout and stderr joined.
fn run_piped(argv: &[String], no_color: bool) -> Vec<u8> {
    let repo = setup_test_repo();
    write_recording(repo.path());
    let home = TempDir::new().expect("fake HOME");
    let tmux = TmuxTestEnv::new();
    let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("git-paw"));
    cmd.args(argv)
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env_remove("NO_COLOR");
    for var in COLOUR_FORCING_VARS {
        cmd.env_remove(var);
    }
    if no_color {
        cmd.env("NO_COLOR", "1");
    }
    tmux.apply(&mut cmd);
    let output = cmd.output().expect("run git-paw");
    let mut bytes = output.stdout;
    bytes.extend_from_slice(&output.stderr);
    bytes
}

fn assert_plain_output(argv: &[String], no_color: bool) {
    let out = run_piped(argv, no_color);
    assert!(
        !String::from_utf8_lossy(&out).trim().is_empty(),
        "`git paw {}` wrote nothing; the guard would pass vacuously",
        argv.join(" ")
    );
    let pos = out.iter().position(|&b| b == ESC);
    assert!(
        pos.is_none(),
        "`git paw {}` (NO_COLOR={}) wrote an ESC byte into piped output near: {:?}",
        argv.join(" "),
        if no_color { "1" } else { "unset" },
        pos.map(
            |p| String::from_utf8_lossy(&out[p.saturating_sub(40)..(p + 40).min(out.len())])
                .into_owned()
        ),
    );
}

// Spec `core-terminal-output`, scenario "Piped output is plain".
#[test]
fn piped_subcommand_output_carries_no_escape_sequence() {
    for argv in command_invocations().iter().chain(&help_invocations()) {
        assert_plain_output(argv, false);
    }
}

/// `NO_COLOR` must not make the piped output any less plain.
#[test]
fn no_color_piped_output_carries_no_escape_sequence() {
    for argv in command_invocations().iter().chain(&help_invocations()) {
        assert_plain_output(argv, true);
    }
}

/// Replay without `--color` prints the recording's text, stripped.
#[test]
fn replay_prints_the_recording_without_its_escapes() {
    let out = run_piped(&["replay".to_string(), RECORDED_BRANCH.to_string()], false);
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("building step one"), "got {text:?}");
    assert!(text.contains("done ok"), "got {text:?}");
}

// Spec `core-terminal-output`, scenario "Explicit colour request is honoured":
// the control for the replay guard — the fixture does carry escapes.
#[test]
fn replay_with_color_passes_the_recording_escapes_through() {
    let out = run_piped(
        &[
            "replay".to_string(),
            "--color".to_string(),
            RECORDED_BRANCH.to_string(),
        ],
        false,
    );
    assert!(
        out.contains(&ESC),
        "replay --color must pass the recording's escapes through; got {:?}",
        String::from_utf8_lossy(&out)
    );
}

/// Runs `git paw --help` on a pseudo-terminal via `script(1)`; `None` when
/// `script` is unavailable.
fn help_on_a_pty(no_color: bool) -> Option<Vec<u8>> {
    let bin = assert_cmd::cargo::cargo_bin("git-paw");
    let bin = bin.to_str()?;
    let mut cmd = Command::new("script");
    if cfg!(target_os = "macos") {
        cmd.args(["-q", "/dev/null", bin, "--help"]);
    } else {
        cmd.args(["-qec", &format!("'{bin}' --help"), "/dev/null"]);
    }
    cmd.env_remove("NO_COLOR").env("TERM", "xterm-256color");
    for var in COLOUR_FORCING_VARS {
        cmd.env_remove(var);
    }
    if no_color {
        cmd.env("NO_COLOR", "1");
    }
    let output = cmd.output().ok()?;
    output.status.success().then_some(output.stdout)
}

// Spec `core-terminal-output`, scenario "NO_COLOR suppresses escapes".
#[test]
fn no_color_suppresses_escapes_on_a_terminal() {
    let Some(coloured) = help_on_a_pty(false) else {
        eprintln!("skipping: script(1) unavailable");
        return;
    };
    assert!(
        coloured.contains(&ESC),
        "control: --help on a terminal is styled; got {:?}",
        String::from_utf8_lossy(&coloured)
    );
    let plain = help_on_a_pty(true).expect("script(1) ran once already");
    assert!(
        String::from_utf8_lossy(&plain).contains("Usage"),
        "got {:?}",
        String::from_utf8_lossy(&plain)
    );
    assert!(
        !plain.contains(&ESC),
        "NO_COLOR=1 --help on a terminal must carry no ESC byte; got {:?}",
        String::from_utf8_lossy(&plain)
    );
}

/// The enumeration must reach real subcommands, or the guards above would
/// pass vacuously.
#[test]
fn help_enumeration_covers_the_documented_subcommands() {
    let invocations = help_invocations();
    for name in ["status", "doctor", "list-clis", "approvals", "start"] {
        assert!(
            invocations.iter().any(|argv| argv[0] == name),
            "help enumeration is missing `{name}`: {invocations:?}"
        );
    }
}
