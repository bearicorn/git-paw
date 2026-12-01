//! E2E tests for `git paw selftest` (capability `selftest`).
//!
//! Each test drives the real `git-paw` binary's `selftest` subcommand from a
//! throwaway git repository and asserts the observable verdict, output, and
//! cleanup. The harness isolates its own tmux socket, broker port, `HOME`, and
//! throwaway repo internally, so these tests need no socket plumbing of their
//! own — they only observe `git paw selftest`'s stdout/stderr, exit code, and
//! filesystem after-effects. They skip when tmux is unavailable.
//!
//! Maps to selftest-harness tasks 4.1–4.5 and the `selftest` spec scenarios.

use std::process::Command as StdCommand;
use std::time::Duration;

use assert_cmd::Command;
use serial_test::serial;

mod helpers;
use helpers::*;

fn cmd() -> Command {
    Command::cargo_bin("git-paw").expect("binary exists")
}

fn tmux_available() -> bool {
    StdCommand::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Lists sessions on the user's **default** tmux socket, with `TMUX_TMPDIR`,
/// `TMUX`, and `TMUX_PANE` stripped so the probe inspects the real default
/// socket rather than the test runner's private one.
fn default_socket_sessions() -> String {
    let out = StdCommand::new("tmux")
        .arg("ls")
        .env_remove("TMUX_TMPDIR")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Parses the session name from the harness's
/// `selftest: session '<name>' booted on its private tmux socket` line.
fn parse_session_name(stdout: &str) -> Option<String> {
    let line = stdout
        .lines()
        .find(|l| l.contains("booted on its private tmux socket"))?;
    let start = line.find('\'')? + 1;
    let end = line[start..].find('\'')? + start;
    Some(line[start..end].to_string())
}

/// One healthy run checks everything a passing selftest promises (tasks
/// 4.1–4.4 and the stripped-environment scenario): it exits 0 and reports a
/// pass, the roster grows on add and shrinks on remove, the session boots on
/// its private socket and never the default one, the throwaway repo under
/// `.git-paw/tmp/selftest/` is removed, a live drive-loop binding beside it
/// is left alone, and a bogus inherited `TMUX` / `TMUX_PANE` does not reach
/// the harness's children (the run would fail if it did).
///
/// The forced-failure path is unit-tested in `src/selftest.rs`
/// (`maybe_force_fail_triggers_only_for_the_named_step`,
/// `step_failure_message_names_the_step`).
#[test]
#[serial]
fn a_healthy_selftest_passes_on_its_own_socket_and_cleans_up() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let tr = setup_test_repo();
    let tmp_dir = tr.path().join(".git-paw").join("tmp").join("selftest");

    // Stand in for a running loop's lease: the harness removes its own
    // namespace, never `.git-paw/tmp/` itself, where the binding lives.
    let binding = git_paw::supervisor::loop_binding::binding_path(tr.path());
    let lease = "{\"held\":\"by a running loop\"}";
    std::fs::create_dir_all(binding.parent().expect("binding has a parent"))
        .expect("create .git-paw/tmp");
    std::fs::write(&binding, lease).expect("stage a binding");

    let out = cmd()
        .current_dir(tr.path())
        .arg("selftest")
        .env("TMUX", "/nonexistent/tmux-socket,99999,0")
        .env("TMUX_PANE", "%999")
        .timeout(Duration::from_secs(90))
        .output()
        .expect("run selftest");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();

    assert!(
        out.status.success(),
        "selftest should exit 0 on a healthy build; stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(stdout.contains("selftest passed"), "{stdout}");
    assert!(
        stdout.contains("roster after add: selftest-a, selftest-b"),
        "both agents after add; stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("roster after remove: selftest-a")
            && !stdout.contains("roster after remove: selftest-a, selftest-b"),
        "only the original agent after remove; stdout:\n{stdout}"
    );

    let session = parse_session_name(&stdout).expect("private-socket line names the session");
    let default_sessions = default_socket_sessions();
    assert!(
        !default_sessions.contains(&session),
        "'{session}' must not appear on the default socket:\n{default_sessions}"
    );

    assert!(
        !tmp_dir.exists(),
        "the throwaway {} should be removed after the run",
        tmp_dir.display()
    );
    assert_eq!(
        std::fs::read_to_string(&binding).ok().as_deref(),
        Some(lease),
        "selftest must neither remove nor rewrite a live drive-loop binding"
    );
}

// --- Mapping note ---
//
// Task 4.6 (the ephemeral broker-port helper returns a free, immediately
// bindable port and two concurrent calls yield distinct ports) is covered by
// the unit tests in `src/selftest.rs`:
// `pick_broker_port_returns_an_immediately_bindable_port` and
// `two_helper_calls_yield_distinct_ports_under_concurrency`, plus the canonical
// helper exercised by every migrated broker test (selftest-harness §3).
//
// Task 4.7 (run two `cargo test` shards concurrently / under `cargo llvm-cov`
// and confirm no "address already in use" broker-port failure) is a
// whole-suite verification step rather than a single test; it is performed
// during the change's verification.
