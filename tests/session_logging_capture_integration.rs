//! Real-tmux e2e guard for session-logging CAPTURE on launch.
//!
//! The capture side of session logging — deriving the per-branch log path,
//! creating the session log directory, and attaching `tmux pipe-pane` — is
//! unit-tested in `src/logging/` (path shape, sanitization, dir creation)
//! and `src/tmux.rs` (the queued `pipe-pane` command shape). What was missing
//! is a launch-time behavioural guard that a logging-enabled `git paw start`
//! actually produces the per-branch log file on disk once a real tmux session
//! is running.
//!
//! Session-logging capture is wired into every launch path via the shared
//! `commands::helpers::attach_session_logging` helper — bare `git paw start`,
//! `--from-specs`, and supervisor. These tests drive the two non-supervisor
//! entry points (`--from-specs` and bare `start`) with `[logging] enabled =
//! true`, broker disabled (pane offset 0), and an `echo` fake CLI so panes
//! boot without an LLM. (Earlier the capture side was attached only on the
//! from-specs path; the bare-start test is the regression guard for that gap.)
//!
//! Isolation (see openspec/changes/test-tmux-isolation):
//!   * tmux runs on a test-owned socket via `helpers::TmuxTestEnv`, so the
//!     spawned server never touches the user's default socket / live
//!     supervisor session;
//!   * HOME/XDG are pointed at a tempdir so session-state writes don't
//!     pollute or collide with the real `~/.../git-paw/sessions/`.
//!
//! The assertion is a poll-until-exists on the capture path inside the
//! per-run session record (`.git-paw/logs/<session>-<started>/`) — never a
//! fixed sleep as the gate.

use std::path::Path;
use std::time::{Duration, Instant};

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

mod helpers;
use helpers::{TmuxTestEnv, setup_test_repo, tmux_test_env};

/// Total budget for the launch-side log file to appear on disk. Generous —
/// the launch subprocess executes the `pipe-pane` command synchronously
/// before returning, so the file is expected almost immediately; the budget
/// only absorbs filesystem-flush jitter.
const LOG_APPEAR_TIMEOUT: Duration = Duration::from_secs(5);

/// Returns `true` when tmux is available on PATH. tmux is a hard dependency,
/// but the skip guard keeps the suite green on a machine that lacks it.
fn tmux_available() -> bool {
    std::process::Command::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// `git-paw` binary builder with HOME/XDG and tmux socket isolation applied,
/// mirroring `tests/e2e_tests.rs::cmd_iso`.
fn cmd_iso(fake_home: &Path, tmux_env: &TmuxTestEnv) -> Command {
    let mut c = Command::cargo_bin("git-paw").expect("binary exists");
    c.env("HOME", fake_home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME");
    tmux_env.apply_assert(&mut c);
    c
}

/// Writes a `.git-paw/config.toml` enabling session logging and an `echo` fake
/// CLI, with no `[specs]`/`[broker]`/`[supervisor]` sections. The absent
/// supervisor section routes `git paw start` to the bare (non-supervisor)
/// launch path, and the absent broker section leaves the dashboard off so
/// coding agents start at pane 0 (offset 0).
fn write_logging_bare_config(repo: &Path) {
    let paw_dir = repo.join(".git-paw");
    std::fs::create_dir_all(&paw_dir).expect("create .git-paw");
    let config = r#"
[logging]
enabled = true

[clis.echo]
command = "echo"
display_name = "Echo"
"#;
    std::fs::write(paw_dir.join("config.toml"), config).expect("write config");
}

/// Writes a `.git-paw/config.toml` enabling session logging, the `OpenSpec`
/// backend, and an `echo` fake CLI. Broker + supervisor omitted so the launch
/// dispatches to the bare from-specs path (no dashboard pane, pane offset 0).
fn write_logging_specs_config(repo: &Path) {
    let paw_dir = repo.join(".git-paw");
    std::fs::create_dir_all(&paw_dir).expect("create .git-paw");
    let config = r#"
[logging]
enabled = true

[specs]
type = "openspec"
dir = "openspec/changes"

[clis.echo]
command = "echo"
display_name = "Echo"
"#;
    std::fs::write(paw_dir.join("config.toml"), config).expect("write config");
}

/// Creates a pending `OpenSpec` change at `<repo>/openspec/changes/<id>/tasks.md`.
fn write_spec(repo: &Path, id: &str) {
    let change_dir = repo.join("openspec/changes").join(id);
    std::fs::create_dir_all(&change_dir).expect("create change dir");
    std::fs::write(change_dir.join("tasks.md"), format!("Implement {id}.\n"))
        .expect("write tasks.md");
}

/// Commits everything currently in the working tree.
fn commit_all(repo: &Path, message: &str) {
    for args in [&["add", "."][..], &["commit", "-m", message][..]] {
        let out = std::process::Command::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// Extracts the session name from the detached-mode launch hint printed by
/// `attach_or_print_hint`: `Session '<name>' started in detached mode.`.
fn parse_session_name(stdout: &str) -> String {
    stdout
        .lines()
        .find_map(|line| {
            line.strip_prefix("Session '")
                .and_then(|rest| rest.split('\'').next())
        })
        .unwrap_or_else(|| panic!("could not parse session name from launch stdout:\n{stdout}"))
        .to_string()
}

/// The per-run session record a launch of `session_name` created under
/// `repo`'s `.git-paw/logs/` — exactly one, created before the launch returns.
fn launched_record(repo: &Path, session_name: &str) -> std::path::PathBuf {
    let records: Vec<_> = git_paw::logging::list_records(repo)
        .expect("logs directory is readable")
        .into_iter()
        .filter(|r| r.session_name == session_name && !r.legacy)
        .collect();
    assert_eq!(
        records.len(),
        1,
        "one record for {session_name}: {records:?}"
    );
    repo.join(".git-paw/logs").join(&records[0].name)
}

/// Polls the filesystem until `path` exists or the timeout elapses. The gate
/// is the existence check with a bounded total budget — the sleep only paces
/// the poll loop, it is never the gate itself.
fn poll_until_exists(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if path.exists() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Queries a pane's `#{pane_pipe}` flag (1 when `pipe-pane` is attached),
/// polling until it reads `"1"` or the timeout elapses. Returns the last
/// observed value.
fn poll_pane_pipe(tmux_env: &TmuxTestEnv, target: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut last = String::new();
    loop {
        let mut cmd = std::process::Command::new("tmux");
        cmd.args(["display-message", "-p", "-t", target, "#{pane_pipe}"]);
        tmux_env.apply(&mut cmd);
        if let Ok(out) = cmd.output() {
            last = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if last == "1" {
                return last;
            }
        }
        if Instant::now() >= deadline {
            return last;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// A logging-enabled `git paw start --from-specs` SHALL create the session log
/// directory and a per-branch log file for every launched worktree, and attach
/// `tmux pipe-pane` to each pane.
///
/// Guards the session-logging capture contract end-to-end:
///   * "Create session log directory" — `.git-paw/logs/<session>/` exists;
///   * "Derive log file path per pane" — the per-branch file lands at the
///     capture path in the per-run session record, with `/` sanitized to
///     `--` (`spec/add-auth` → `spec--add-auth.cast`);
///   * "Attach pipe-pane to capture output" — asserted directly via the
///     pane's `#{pane_pipe}` flag, and consequentially by the recording (which
///     the piped `git paw __record` process creates).
#[test]
#[serial]
fn logging_enabled_start_creates_per_branch_logs() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }

    let tr = setup_test_repo();
    let fake_home = TempDir::new().expect("home tempdir");
    let tmux_env = tmux_test_env();

    write_logging_specs_config(tr.path());
    write_spec(tr.path(), "add-auth");
    write_spec(tr.path(), "add-api");
    commit_all(tr.path(), "add specs and logging config");

    // Real (non-dry-run) launch. assert_cmd's `output()` runs the binary in a
    // non-TTY child, so `attach_or_print_hint` prints the detached-mode hint
    // and returns Ok instead of blocking on `tmux attach`.
    let output = cmd_iso(fake_home.path(), &tmux_env)
        .current_dir(tr.path())
        .args(["start", "--from-specs", "--cli", "echo"])
        .output()
        .expect("run start --from-specs");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "logging-enabled from-specs launch should succeed; stdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let session_name = parse_session_name(&stdout);

    // Ensure the live tmux session is torn down regardless of assertion
    // outcome. Dropping `tmux_env` also removes the socket dir (killing the
    // server), but an explicit kill keeps the test honest per the task.
    let kill = |tmux_env: &TmuxTestEnv, name: &str| {
        let mut cmd = std::process::Command::new("tmux");
        cmd.args(["kill-session", "-t", name]);
        tmux_env.apply(&mut cmd);
        let _ = cmd.output();
    };

    // Core guard: the per-branch log file appears at the exact path the
    // production derivation produces. `spec/<id>` sanitizes to `spec--<id>.cast`.
    let record = launched_record(tr.path(), &session_name);
    let branches = ["spec/add-auth", "spec/add-api"];
    for branch in branches {
        // The record directory holds one `/`→`--` sanitized file per branch.
        let log_path = record.join(format!("{}.cast", branch.replace('/', "--")));

        if !poll_until_exists(&log_path, LOG_APPEAR_TIMEOUT) {
            kill(&tmux_env, &session_name);
            panic!(
                "per-branch log file was not created within {:?} at {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
                LOG_APPEAR_TIMEOUT,
                log_path.display()
            );
        }
    }

    // The record directory is owner-only.
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&record).unwrap().permissions())
            & 0o777,
        0o700
    );

    // Direct pipe-pane-attach proof: pane 0.0 (first worktree, no broker
    // offset) reports `#{pane_pipe} == 1`. Panes stay alive as shells after
    // the fake `echo` CLI exits, so the flag is observable.
    let pane_pipe = poll_pane_pipe(
        &tmux_env,
        &format!("{session_name}:0.0"),
        Duration::from_secs(3),
    );

    // Tear down before the final assertion so a failing pipe check still
    // leaves no session behind.
    kill(&tmux_env, &session_name);

    assert_eq!(
        pane_pipe, "1",
        "pipe-pane should be attached to pane {session_name}:0.0 (#{{pane_pipe}} == 1), got {pane_pipe:?}"
    );
}

/// The bare (non-`--from-specs`) `git paw start` path SHALL also honour the
/// session-logging capture contract: with `[logging] enabled = true` it creates
/// the session log directory, a per-branch log file for every launched
/// worktree, and attaches `tmux pipe-pane` to each coding-agent pane.
///
/// Regression guard for the wiring gap where session logging was attached only
/// on the from-specs launch path — a logging-enabled bare `git paw start`
/// produced no logs at all, contradicting the unscoped "Attach pipe-pane to
/// capture output" requirement (*when logging is enabled and a pane is
/// created*). Broker is off, so agents start at pane 0 (offset 0); one branch
/// carries a `/` to also exercise filename sanitization on this path.
#[test]
#[serial]
fn logging_enabled_bare_start_creates_per_branch_logs() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }

    let tr = setup_test_repo();
    let fake_home = TempDir::new().expect("home tempdir");
    let tmux_env = tmux_test_env();

    write_logging_bare_config(tr.path());
    commit_all(tr.path(), "add logging config");

    // Bare launch: `--branches`/`--cli` supplied so interactive selection is
    // skipped; the branches are created as fresh worktrees. No `[specs]`
    // section → the interactive (non-supervisor) start path.
    let output = cmd_iso(fake_home.path(), &tmux_env)
        .current_dir(tr.path())
        .args(["start", "--cli", "echo", "--branches", "feat/log-a,plain-b"])
        .output()
        .expect("run bare start");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "logging-enabled bare launch should succeed; stdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let session_name = parse_session_name(&stdout);

    let kill = |tmux_env: &TmuxTestEnv, name: &str| {
        let mut cmd = std::process::Command::new("tmux");
        cmd.args(["kill-session", "-t", name]);
        tmux_env.apply(&mut cmd);
        let _ = cmd.output();
    };

    // Per-branch log files appear at the exact derived paths; `feat/log-a`
    // sanitizes to `feat--log-a.cast`, `plain-b` stays `plain-b.cast`.
    let record = launched_record(tr.path(), &session_name);
    let branches = ["feat/log-a", "plain-b"];
    for branch in branches {
        // The record directory holds one `/`→`--` sanitized file per branch.
        let log_path = record.join(format!("{}.cast", branch.replace('/', "--")));
        if !poll_until_exists(&log_path, LOG_APPEAR_TIMEOUT) {
            kill(&tmux_env, &session_name);
            panic!(
                "per-branch log file was not created within {:?} at {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
                LOG_APPEAR_TIMEOUT,
                log_path.display()
            );
        }
    }

    // The record directory is owner-only.
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&record).unwrap().permissions())
            & 0o777,
        0o700
    );

    // Direct pipe-pane-attach proof on the first agent pane (offset 0, no
    // broker dashboard).
    let pane_pipe = poll_pane_pipe(
        &tmux_env,
        &format!("{session_name}:0.0"),
        Duration::from_secs(3),
    );

    // Live capture under tmux: a marker the surface prints lands in an
    // output event of that agent's recording.
    let marker = "paw-live-capture-marker";
    let mut send = std::process::Command::new("tmux");
    send.args([
        "send-keys",
        "-t",
        &format!("{session_name}:0.0"),
        &format!("echo {marker}"),
        "Enter",
    ]);
    tmux_env.apply(&mut send);
    let _ = send.output();
    let recording = record.join("feat--log-a.cast");
    let deadline = Instant::now() + LOG_APPEAR_TIMEOUT;
    let mut output = String::new();
    while Instant::now() < deadline {
        let recorded = std::fs::read_to_string(&recording).unwrap_or_default();
        output = git_paw::logging::cast::output_data(&recorded);
        if output.contains(marker) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    kill(&tmux_env, &session_name);

    assert_eq!(
        pane_pipe, "1",
        "pipe-pane should be attached to bare-start pane {session_name}:0.0, got {pane_pipe:?}"
    );
    assert!(
        output.contains(marker),
        "the marker was not recorded in {}: {output:?}",
        recording.display()
    );
}

/// Writes a bare logging config with the `echo` fake CLI and the given extra
/// TOML appended (a `[broker]` section, `capture_terminal`, ...).
fn write_bare_config_with(repo: &Path, logging_extra: &str, extra: &str) {
    let paw_dir = repo.join(".git-paw");
    std::fs::create_dir_all(&paw_dir).expect("create .git-paw");
    let config = format!(
        "default_cli = \"echo\"\n\n[logging]\nenabled = true\n{logging_extra}\n\
         [clis.echo]\ncommand = \"echo\"\ndisplay_name = \"Echo\"\n{extra}"
    );
    std::fs::write(paw_dir.join("config.toml"), config).expect("write config");
}

/// Every pane of `session` (all windows) as `(target, pane_pipe)`.
fn pane_pipes(tmux_env: &TmuxTestEnv, session: &str) -> Vec<(String, String)> {
    let mut cmd = std::process::Command::new("tmux");
    cmd.args([
        "list-panes",
        "-s",
        "-t",
        session,
        "-F",
        "#{window_index}.#{pane_index} #{pane_pipe}",
    ]);
    tmux_env.apply(&mut cmd);
    let out = cmd.output().expect("tmux list-panes");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(t, p)| (t.to_string(), p.to_string()))
        .collect()
}

/// Number of agent entries in the record's `manifest.json`.
fn manifest_agents(record: &Path) -> usize {
    let raw = std::fs::read_to_string(record.join("manifest.json")).expect("manifest written");
    let manifest: serde_json::Value = serde_json::from_str(&raw).expect("manifest is JSON");
    assert_eq!(manifest["version"], 1);
    manifest["agents"].as_array().map_or(0, Vec::len)
}

fn mode(path: &Path) -> u32 {
    std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(path).unwrap().permissions()) & 0o777
}

/// Runs `git paw <args>` in `repo` and returns `(success, stdout, stderr)`.
fn paw(repo: &Path, home: &Path, tmux_env: &TmuxTestEnv, args: &[&str]) -> (bool, String, String) {
    let out = cmd_iso(home, tmux_env)
        .current_dir(repo)
        .args(args)
        .timeout(Duration::from_secs(60))
        .output()
        .expect("run git-paw");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn kill_session(tmux_env: &TmuxTestEnv, name: &str) {
    let mut cmd = std::process::Command::new("tmux");
    cmd.args(["kill-session", "-t", name]);
    tmux_env.apply(&mut cmd);
    let _ = cmd.output();
}

/// Capture follows every coding-agent surface path into the run's record:
///   * "Capture attached on hot-attach" — `git paw add` streams the new pane;
///   * "Capture attached on recovery" — every recreated pane streams again and
///     an existing capture keeps its content, with new output appended;
///   * "Symlinked capture path is refused" — a planted link is skipped with a
///     warning naming it, its target unchanged, the other agents captured;
///   * "Recovery reuses the record" / "Recovery does not duplicate entries";
///   * "No event record without the broker" and "Record files are owner-only".
#[test]
#[serial]
fn capture_follows_hot_attach_and_recovery_into_the_same_record() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let tr = setup_test_repo();
    let home = TempDir::new().expect("home tempdir");
    let tmux_env = tmux_test_env();
    write_bare_config_with(tr.path(), "", "");
    commit_all(tr.path(), "add logging config");

    let (ok, stdout, stderr) = paw(
        tr.path(),
        home.path(),
        &tmux_env,
        &["start", "--cli", "echo", "--branches", "feat/a,feat/b"],
    );
    assert!(ok, "start failed; stdout:\n{stdout}\nstderr:\n{stderr}");
    let session = parse_session_name(&stdout);
    let record = launched_record(tr.path(), &session);
    let (a_log, b_log, c_log) = (
        record.join("feat--a.cast"),
        record.join("feat--b.cast"),
        record.join("feat--c.cast"),
    );
    assert_eq!(manifest_agents(&record), 2);
    assert!(
        !record.join("events.jsonl").exists(),
        "no broker, no events"
    );
    // The recorders create the captures as their streams start.
    for file in [&a_log, &b_log] {
        assert!(
            poll_until_exists(file, LOG_APPEAR_TIMEOUT),
            "{}",
            file.display()
        );
    }
    for file in [record.join("manifest.json"), a_log.clone(), b_log.clone()] {
        assert_eq!(mode(&file), 0o600, "{}", file.display());
    }

    // Hot-attach.
    let (ok, add_out, add_err) = paw(
        tr.path(),
        home.path(),
        &tmux_env,
        &["add", "feat/c", "--cli", "echo"],
    );
    let added_pipe = poll_pane_pipe(&tmux_env, &format!("{session}:0.2"), Duration::from_secs(3));
    if !ok || added_pipe != "1" {
        kill_session(&tmux_env, &session);
        panic!("add: ok={ok} pipe={added_pipe:?}\nstdout:\n{add_out}\nstderr:\n{add_err}");
    }
    assert!(poll_until_exists(&c_log, LOG_APPEAR_TIMEOUT));
    assert_eq!(manifest_agents(&record), 3);

    // Stop the terminal session out from under the saved one, note feat/a's
    // recording so far, and plant a link at feat/b's.
    kill_session(&tmux_env, &session);
    let before = std::fs::read_to_string(&a_log).unwrap();
    let outside = tr.path().join("outside.txt");
    std::fs::write(&outside, "keep").unwrap();
    std::fs::remove_file(&b_log).unwrap();
    std::os::unix::fs::symlink(&outside, &b_log).unwrap();

    let (_, rec_out, rec_err) = paw(tr.path(), home.path(), &tmux_env, &["start"]);
    let pipes: Vec<String> = (0..3)
        .map(|i| {
            poll_pane_pipe(
                &tmux_env,
                &format!("{session}:0.{i}"),
                Duration::from_secs(3),
            )
        })
        .collect();
    let deadline = Instant::now() + LOG_APPEAR_TIMEOUT;
    let mut a_content = std::fs::read_to_string(&a_log).unwrap_or_default();
    while a_content.len() <= before.len() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
        a_content = std::fs::read_to_string(&a_log).unwrap_or_default();
    }
    kill_session(&tmux_env, &session);

    assert_eq!(
        pipes,
        ["1", "0", "1"],
        "a and c captured, b refused; stdout:\n{rec_out}\nstderr:\n{rec_err}"
    );
    assert!(
        rec_err.contains("feat--b.cast"),
        "warning names the link; stderr:\n{rec_err}"
    );
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
    assert!(
        a_content.starts_with(&before) && a_content.len() > before.len(),
        "content preserved and appended: {a_content:?}"
    );
    // Recording continues across recovery: one header, then events only.
    let headers = a_content
        .lines()
        .filter(|l| serde_json::from_str::<serde_json::Value>(l).is_ok_and(|v| v.is_object()))
        .count();
    assert_eq!(headers, 1, "{a_content:?}");
    assert_eq!(
        launched_record(tr.path(), &session),
        record,
        "recovery reuses the record"
    );
    assert_eq!(manifest_agents(&record), 3, "recovery adds no entries");
}

/// "Non-agent surfaces are not captured", "Not attached when terminal
/// capture is turned off" and "pipe-pane not attached when logging disabled":
/// with the broker on, only coding-agent panes ever stream; with
/// `capture_terminal = false` none do, yet the record and its manifest are
/// still written; with logging disabled nothing is written under
/// `.git-paw/logs/`.
#[test]
#[serial]
fn only_coding_agent_panes_stream_and_only_when_capture_is_on() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    for (capture, expected_streams) in [("", 2), ("capture_terminal = false", 0), ("disabled", 0)] {
        let tr = setup_test_repo();
        let home = TempDir::new().expect("home tempdir");
        let tmux_env = tmux_test_env();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("free port")
            .port();
        write_bare_config_with(
            tr.path(),
            capture,
            &format!("\n[broker]\nenabled = true\nport = {port}\n"),
        );
        if capture == "disabled" {
            let path = tr.path().join(".git-paw/config.toml");
            let raw = std::fs::read_to_string(&path).unwrap();
            std::fs::write(
                &path,
                raw.replace("enabled = true\ndisabled", "enabled = false"),
            )
            .unwrap();
        }
        commit_all(tr.path(), "add logging config");

        let (ok, stdout, stderr) = paw(
            tr.path(),
            home.path(),
            &tmux_env,
            &["start", "--cli", "echo", "--branches", "feat/a,feat/b"],
        );
        let session = if ok {
            parse_session_name(&stdout)
        } else {
            String::new()
        };
        // Let any stream the launch started register on its pane.
        if expected_streams > 0 {
            let _ = poll_pane_pipe(&tmux_env, &format!("{session}:0.1"), Duration::from_secs(3));
            let _ = poll_pane_pipe(&tmux_env, &format!("{session}:0.2"), Duration::from_secs(3));
        }
        let pipes = pane_pipes(&tmux_env, &session);
        kill_session(&tmux_env, &session);
        assert!(ok, "start failed; stdout:\n{stdout}\nstderr:\n{stderr}");

        let streaming: Vec<_> = pipes.iter().filter(|(_, p)| p == "1").collect();
        assert_eq!(
            streaming.len(),
            expected_streams,
            "{capture:?}: panes {pipes:?}"
        );
        assert!(
            pipes.len() > expected_streams,
            "the session has non-agent surfaces too: {pipes:?}"
        );
        if capture == "disabled" {
            assert!(!tr.path().join(".git-paw/logs").exists());
            continue;
        }
        let record = launched_record(tr.path(), &session);
        assert_eq!(manifest_agents(&record), 2, "{capture:?}");
        if expected_streams == 0 {
            assert!(!record.join("feat--a.cast").exists());
        }
    }
}
