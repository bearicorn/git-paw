//! Standing guard for the `core-terminal-output` policy: a git-paw
//! subcommand's human-readable output carries no escape sequence when stdout
//! is not a terminal, nor when `NO_COLOR` is set.
//!
//! Each command runs with stdout and stderr piped in a sandbox with its own
//! `HOME`, XDG directories and tmux socket, and must write something (so a
//! command that failed to start cannot pass by printing nothing).
//!
//! The policy's two exceptions are output the user asked for as the recorded
//! terminal bytes, so neither is in the standing lists: `replay <agent>
//! --raw` writes the capture unmodified, and `replay <agent> --cast` hands
//! the recording, unmodified, to `asciinema`. Each has its own test below.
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

/// The fixture session record's directory name.
const RECORD: &str = "paw-recorded-20261018T100000Z";

/// The fixture record's manifest: one agent on [`RECORDED_BRANCH`].
const MANIFEST: &str = r#"{"version":1,"session":"paw-recorded","repo_path":"/repo","started_at":"2026-10-18T10:00:00Z","agents":[{"agent_id":"feat-recorded","branch":"feat/recorded","cli":"claude","worktree_path":"/wt","start_commit":"","attached_at":"2026-10-18T10:00:01Z"}]}"#;

/// The fixture record's broker events: a status whose message carries a
/// colour code and a clipboard-write sequence.
const EVENTS: &str = "{\"seq\":1,\"timestamp_unix_secs\":1792317602,\"message\":{\"type\":\"agent.status\",\"agent_id\":\"feat-recorded\",\"payload\":{\"status\":\"working\",\"modified_files\":[],\"message\":\"\\u001b[31mred\\u001b]52;c;ZXZpbA==\\u0007\"}}}\n";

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
        // The timeline sanitizes the record's escapes.
        &["replay"],
        &["replay", "--list"],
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

/// Writes the fixture session record into `repo`'s session logs: its
/// manifest, its broker events and the terminal capture.
fn write_recording(repo: &Path) {
    let dir = repo.join(".git-paw").join("logs").join(RECORD);
    std::fs::create_dir_all(&dir).expect("create log dir");
    std::fs::write(dir.join("manifest.json"), MANIFEST).expect("write manifest");
    std::fs::write(dir.join("events.jsonl"), EVENTS).expect("write events");
    std::fs::write(
        dir.join(format!("{}.log", RECORDED_BRANCH.replace('/', "--"))),
        RECORDING,
    )
    .expect("write recording");
}

/// Runs `git paw <argv>` piped in an isolated sandbox holding the fixture
/// recording; returns its stdout and stderr joined.
fn run_piped(argv: &[String], no_color: bool) -> Vec<u8> {
    let output = run_piped_output(argv, no_color);
    let mut bytes = output.stdout;
    bytes.extend_from_slice(&output.stderr);
    bytes
}

/// [`run_piped`], returning the process output.
fn run_piped_output(argv: &[String], no_color: bool) -> std::process::Output {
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
    cmd.output().expect("run git-paw")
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

// Spec `core-terminal-output`, scenario "The replay timeline is plain when
// the record holds escapes".
#[test]
fn the_replay_timeline_is_plain_when_the_record_holds_escapes() {
    let out = run_piped(&["replay".to_string()], false);
    let text = String::from_utf8_lossy(&out);
    assert!(!out.contains(&ESC), "got {text:?}");
    assert!(text.contains("working: red"), "got {text:?}");
}

// Spec `core-terminal-output`, scenario "Explicit colour request is honoured":
// the control for the replay guard — the fixture does carry escapes, and
// `--raw` writes them unmodified even under `NO_COLOR`.
#[test]
fn explicit_colour_request_is_honoured() {
    let output = run_piped_output(
        &[
            "replay".to_string(),
            RECORDED_BRANCH.to_string(),
            "--raw".to_string(),
        ],
        true,
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        RECORDING.as_bytes(),
        "replay --raw must write the capture byte for byte"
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

// Spec `core-terminal-output`, scenario "Cast playback is given the
// recording unmodified": under `NO_COLOR`, `--cast` hands `asciinema` the
// recording file itself, escape sequences included.
#[test]
fn cast_playback_is_given_the_recording_unmodified() {
    use std::os::unix::fs::PermissionsExt;

    let repo = setup_test_repo();
    let dir = repo.path().join(".git-paw").join("logs").join(RECORD);
    std::fs::create_dir_all(&dir).expect("create log dir");
    std::fs::write(dir.join("manifest.json"), MANIFEST).expect("write manifest");
    let cast = format!(
        "{{\"version\":2,\"width\":80,\"height\":24,\"timestamp\":1792317600}}\n[0.1,\"o\",{}]\n",
        serde_json::to_string("\x1b[31mred\x1b[0m").unwrap()
    );
    let recording = dir.join(format!("{}.cast", RECORDED_BRANCH.replace('/', "--")));
    std::fs::write(&recording, &cast).expect("write recording");

    // A stub `asciinema` that copies the file it is asked to play.
    let bin = TempDir::new().expect("bin dir");
    let played = bin.path().join("played.cast");
    let stub = bin.path().join("asciinema");
    std::fs::write(
        &stub,
        format!("#!/bin/sh\ncp \"$2\" '{}'\n", played.display()),
    )
    .expect("write stub");
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let home = TempDir::new().expect("fake HOME");
    let output = Command::new(assert_cmd::cargo::cargo_bin("git-paw"))
        .args(["replay", RECORDED_BRANCH, "--cast"])
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("PATH", path)
        .env("NO_COLOR", "1")
        .output()
        .expect("run git-paw");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        std::fs::read_to_string(&played).expect("asciinema ran"),
        cast
    );
    assert_eq!(std::fs::read_to_string(&recording).unwrap(), cast);
}
