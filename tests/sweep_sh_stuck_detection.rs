//! Fixture tests for the bug-4 stuck-on-prompt detection in
//! `<repo>/.git-paw/scripts/sweep.sh`.
//!
//! Drives the `stuck-eval` subcommand (the per-agent decision factored out of
//! `detect-stuck` so it can run without tmux): a scripted pane capture is fed
//! on stdin together with an agent id and a `last_seen_seconds` value. A
//! localhost stub records every `POST /publish` body so the tests can assert:
//!
//! - a permission prompt with a stale heartbeat publishes `agent.status` with
//!   `phase: "stuck-on-prompt"` and `detail.captured_prompt`;
//! - a permission prompt with a fresh heartbeat does NOT publish;
//! - a paste-buffer (`Pasted text #N`) capture publishes with the
//!   paste-buffer variant annotation;
//! - a repeated detection of the same (agent, prompt-shape) is deduped.
//!
//! Maps to openspec/changes/auto-approve-scope-v0-6-x/specs/stuck-prompt-detection/spec.md

#[path = "helpers/packages.rs"]
mod packages;
#[path = "helpers/script_cmd.rs"]
mod script_cmd;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command as StdCommand;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serial_test::serial;
use tempfile::TempDir;

/// Directory holding the freshly built binary, prepended to `stuck-eval`'s
/// child `PATH` so `git paw __prompt-profile` (sourced by sweep.sh via
/// `discover_prompt_profile_field`) resolves to THIS build rather than
/// falling back to the script's hardcoded capitalised literal. Mirrors
/// `tests/sweep_sh_live_gate_parity.rs`'s `built_bin_dir`. Without this, CI
/// (which has no `git-paw` on `PATH`) only ever exercises the fallback path,
/// masking a case-sensitivity mismatch that only bites once markers are
/// binary-sourced (and therefore lowercased).
fn built_bin_dir() -> std::path::PathBuf {
    assert_cmd::cargo::cargo_bin("git-paw")
        .parent()
        .expect("built binary has a parent dir")
        .to_path_buf()
}

/// `PATH` with the built binary's directory prepended (`binary_on_path:
/// true`) or deliberately excluded (`false`, forcing sweep.sh's fallback
/// literal) — used by task 8.3's binary-vs-fallback equivalence test.
fn resolved_path(binary_on_path: bool) -> String {
    let base = std::env::var("PATH").unwrap_or_default();
    if binary_on_path {
        format!("{}:{}", built_bin_dir().display(), base)
    } else {
        base
    }
}

fn init_git_repo(dir: &std::path::Path) {
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "test@test.com"][..],
        &["config", "user.name", "Test"][..],
    ] {
        let st = StdCommand::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .expect("git");
        assert!(st.success());
    }
    fs::write(dir.join("README.md"), "# test").expect("write readme");
    let _ = StdCommand::new("git")
        .current_dir(dir)
        .args(["add", "."])
        .status();
    let _ = StdCommand::new("git")
        .current_dir(dir)
        .args(["commit", "-m", "initial"])
        .status();
}

/// Stub broker that records every `POST /publish` body. Replies 202 to POST
/// and a small JSON to anything else. Returns (port, recorded bodies, stop).
fn spawn_publish_recorder() -> (u16, Arc<Mutex<Vec<String>>>, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    let port = listener.local_addr().unwrap().port();
    let bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let bodies_c = Arc::clone(&bodies);
    let stop_c = Arc::clone(&stop);
    thread::spawn(move || {
        listener.set_nonblocking(true).expect("nonblocking");
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !stop_c.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            match listener.accept() {
                Ok((mut socket, _)) => {
                    socket
                        .set_read_timeout(Some(Duration::from_millis(500)))
                        .ok();
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 2048];
                    // Read until the socket stalls (best-effort full request).
                    loop {
                        match socket.read(&mut chunk) {
                            Ok(n) if n > 0 => {
                                buf.extend_from_slice(&chunk[..n]);
                                if n < chunk.len() {
                                    break;
                                }
                            }
                            _ => break,
                        }
                    }
                    let req = String::from_utf8_lossy(&buf).to_string();
                    if req.starts_with("POST") {
                        if let Some(idx) = req.find("\r\n\r\n") {
                            let body = req[idx + 4..].to_string();
                            bodies_c.lock().unwrap().push(body);
                        }
                        let _ =
                            socket.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n");
                    } else {
                        let body = r#"{"agents":[]}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = socket.write_all(resp.as_bytes());
                    }
                    let _ = socket.flush();
                }
                Err(_) => thread::sleep(Duration::from_millis(25)),
            }
        }
    });
    (port, bodies, stop)
}

struct Fixture {
    _tmp: TempDir,
    sweep: std::path::PathBuf,
    root: std::path::PathBuf,
    bodies: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    port: u16,
}

fn setup() -> Fixture {
    let tmp = TempDir::new().expect("tempdir");
    init_git_repo(tmp.path());
    let sweep = packages::install_helper("sweep.sh", &tmp.path().join(".git-paw/scripts"));

    let (port, bodies, stop) = spawn_publish_recorder();
    fs::write(
        tmp.path().join(".git-paw/config.toml"),
        format!("[broker]\nenabled = true\nport = {port}\n"),
    )
    .expect("write config");

    let root = tmp.path().to_path_buf();
    Fixture {
        _tmp: tmp,
        sweep,
        root,
        bodies,
        stop,
        port,
    }
}

/// Rewrites the fixture's `config.toml` to add a `[supervisor]` block with the
/// given body (e.g. `"context_bloat_threshold_k = 200\n"`), preserving the
/// recorder broker port so the detector still publishes to the stub.
fn set_supervisor_config(fx: &Fixture, supervisor_body: &str) {
    fs::write(
        fx.root.join(".git-paw/config.toml"),
        format!(
            "[broker]\nenabled = true\nport = {}\n[supervisor]\n{supervisor_body}",
            fx.port
        ),
    )
    .expect("rewrite config with [supervisor]");
}

/// Seeds the no-progress snapshot file `.git-paw/.sweep-progress` with a single
/// `agent<TAB>checkbox<TAB>commit<TAB>timestamp` line so a test can pin the
/// prior snapshot (and its age) without waiting real wall-clock time.
fn seed_progress(fx: &Fixture, agent: &str, checkbox: &str, commit: &str, ts: u64) {
    fs::write(
        fx.root.join(".git-paw/.sweep-progress"),
        format!("{agent}\t{checkbox}\t{commit}\t{ts}\n"),
    )
    .expect("seed .sweep-progress");
}

/// Runs `stuck-eval` with the full positional arg set (`checkbox_count`,
/// `commit_count`, `blocked_age_seconds`) and an explicit choice of whether
/// the built `git-paw` binary is resolvable on `PATH`; pass "" for any arg
/// the branch under test does not use.
#[allow(clippy::too_many_arguments)]
fn run_stuck_eval_full_with_path(
    fx: &Fixture,
    agent: &str,
    last_seen: u64,
    checkbox: &str,
    commit: &str,
    blocked_age: &str,
    capture: &str,
    binary_on_path: bool,
) -> String {
    let mut child = script_cmd::bash()
        .arg(&fx.sweep)
        .arg("stuck-eval")
        .arg(agent)
        .arg(last_seen.to_string())
        .arg(checkbox)
        .arg(commit)
        .arg(blocked_age)
        .current_dir(&fx.root)
        .env("PATH", resolved_path(binary_on_path))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn sweep.sh");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(capture.as_bytes())
        .unwrap();
    let out = child.wait_with_output().expect("wait");
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// Runs `stuck-eval` with the built binary resolvable on `PATH` (task 8.2),
/// so `git paw __prompt-profile` sources the real, lowercased markers rather
/// than sweep.sh's hardcoded capitalised fallback literal — every test using
/// this helper exercises the same path a real install does.
#[allow(clippy::too_many_arguments)]
fn run_stuck_eval_full(
    fx: &Fixture,
    agent: &str,
    last_seen: u64,
    checkbox: &str,
    commit: &str,
    blocked_age: &str,
    capture: &str,
) -> String {
    run_stuck_eval_full_with_path(
        fx,
        agent,
        last_seen,
        checkbox,
        commit,
        blocked_age,
        capture,
        true,
    )
}

fn run_stuck_eval(fx: &Fixture, agent: &str, last_seen: u64, capture: &str) -> String {
    run_stuck_eval_full(fx, agent, last_seen, "", "", "", capture)
}

/// Polls until the recorder has captured at least `min` publishes, or the
/// timeout elapses. The curl POST completes before `run_stuck_eval` returns,
/// but the recorder thread records the body asynchronously — a fixed sleep
/// raced under parallel load (W2-9 flake). Polling closes that window.
fn wait_for_bodies(fx: &Fixture, min: usize, timeout: Duration) {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if fx.bodies.lock().unwrap().len() >= min {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[serial]
fn permission_prompt_with_stale_heartbeat_publishes_stuck() {
    let fx = setup();
    let out = run_stuck_eval(
        &fx,
        "feat-x",
        45,
        "tool output\nDo you want to proceed?\n  1. Yes\n  2. No\n",
    );
    // Wait (bounded) for the recorder to capture the publish.
    wait_for_bodies(&fx, 1, Duration::from_secs(5));
    fx.stop.store(true, Ordering::SeqCst);
    // An exact phase assertion, not `out.contains("stuck")` — that vacuous
    // check is satisfied by `not-stuck` too (task 8.4).
    assert!(
        out.contains("published (phase=stuck-on-prompt)"),
        "expected the stuck-on-prompt phase publish, got: {out}"
    );
    let bodies = fx.bodies.lock().unwrap();
    assert_eq!(
        bodies.len(),
        1,
        "expected exactly one publish, got {bodies:?}"
    );
    let v: serde_json::Value = serde_json::from_str(&bodies[0]).expect("valid json");
    assert_eq!(v["type"], "agent.status");
    assert_eq!(v["agent_id"], "feat-x");
    assert_eq!(v["payload"]["phase"], "stuck-on-prompt");
    assert!(
        v["payload"]["detail"]["captured_prompt"]
            .as_str()
            .unwrap()
            .contains("Do you want to proceed?"),
        "captured_prompt must carry the prompt text: {}",
        bodies[0]
    );
}

/// Task 8.3: a capitalised permission prompt (`Do you want to proceed?`)
/// classifies identically whether the markers come from the resolvable
/// `git-paw` binary (lowercased, per `approval_markers`) or from sweep.sh's
/// own capitalised fallback literal — the marker SOURCE must not change the
/// verdict. Two separate fixtures (and tmp dirs) avoid the dedup window
/// treating the second run as a repeat.
#[test]
#[serial]
fn marker_source_does_not_change_the_verdict() {
    let capture = "tool output\nDo you want to proceed?\n  1. Yes\n  2. No\n";

    let fx_binary = setup();
    let binary_out =
        run_stuck_eval_full_with_path(&fx_binary, "feat-src-bin", 45, "", "", "", capture, true);
    wait_for_bodies(&fx_binary, 1, Duration::from_secs(5));
    fx_binary.stop.store(true, Ordering::SeqCst);

    let fx_fallback = setup();
    let fallback_out = run_stuck_eval_full_with_path(
        &fx_fallback,
        "feat-src-fallback",
        45,
        "",
        "",
        "",
        capture,
        false,
    );
    wait_for_bodies(&fx_fallback, 1, Duration::from_secs(5));
    fx_fallback.stop.store(true, Ordering::SeqCst);

    assert!(
        binary_out.contains("published (phase=stuck-on-prompt)"),
        "binary-sourced markers must classify stuck-on-prompt, got: {binary_out}"
    );
    assert!(
        fallback_out.contains("published (phase=stuck-on-prompt)"),
        "fallback markers must classify stuck-on-prompt, got: {fallback_out}"
    );
}

#[test]
#[serial]
fn permission_prompt_with_fresh_heartbeat_does_not_publish() {
    let fx = setup();
    let out = run_stuck_eval(&fx, "feat-y", 5, "Do you want to proceed?\n");
    thread::sleep(Duration::from_millis(200));
    fx.stop.store(true, Ordering::SeqCst);
    assert!(
        out.contains("not-stuck"),
        "fresh heartbeat must be not-stuck, got: {out}"
    );
    assert!(
        fx.bodies.lock().unwrap().is_empty(),
        "fresh heartbeat must not publish"
    );
}

#[test]
#[serial]
fn paste_buffer_capture_publishes_paste_variant() {
    let fx = setup();
    run_stuck_eval(&fx, "feat-z", 60, "Pasted text #3 (240 lines)\n");
    wait_for_bodies(&fx, 1, Duration::from_secs(5));
    fx.stop.store(true, Ordering::SeqCst);
    let bodies = fx.bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1, "expected one publish, got {bodies:?}");
    let v: serde_json::Value = serde_json::from_str(&bodies[0]).unwrap();
    assert_eq!(v["payload"]["phase"], "stuck-on-prompt");
    assert_eq!(
        v["payload"]["detail"]["variant"], "paste-buffer",
        "paste-buffer capture must annotate the variant: {}",
        bodies[0]
    );
}

#[test]
#[serial]
fn repeated_detection_is_deduped() {
    let fx = setup();
    let cap = "Do you want to proceed?\n";
    run_stuck_eval(&fx, "feat-x", 45, cap);
    run_stuck_eval(&fx, "feat-x", 50, cap);
    wait_for_bodies(&fx, 1, Duration::from_secs(5));
    fx.stop.store(true, Ordering::SeqCst);
    assert_eq!(
        fx.bodies.lock().unwrap().len(),
        1,
        "a persistently stuck agent publishes exactly once per window"
    );
}

// ---------------------------------------------------------------------------
// supervisor-stuck-bloat-detection: the four new stuck shapes.
// ---------------------------------------------------------------------------

/// 4.1 — a stream-timeout / transport-error marker in a pane publishes
/// `phase: "stuck-stream-timeout"` with the captured prompt.
#[test]
#[serial]
fn stream_timeout_marker_publishes_stuck_stream_timeout() {
    let fx = setup();
    let out = run_stuck_eval_full(
        &fx,
        "feat-st",
        60,
        "",
        "",
        "",
        "compiling the workspace\nRequest timed out\n",
    );
    wait_for_bodies(&fx, 1, Duration::from_secs(5));
    fx.stop.store(true, Ordering::SeqCst);
    assert!(out.contains("stuck"), "expected stuck output, got: {out}");
    let bodies = fx.bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1, "expected one publish, got {bodies:?}");
    let v: serde_json::Value = serde_json::from_str(&bodies[0]).expect("valid json");
    assert_eq!(v["type"], "agent.status");
    assert_eq!(v["agent_id"], "feat-st");
    assert_eq!(v["payload"]["phase"], "stuck-stream-timeout");
    assert!(
        v["payload"]["detail"]["captured_prompt"]
            .as_str()
            .unwrap()
            .contains("Request timed out"),
        "captured_prompt must carry the marker text: {}",
        bodies[0]
    );
}

/// 4.2a — a `/clear to save Nk tokens` hint at/over the threshold publishes
/// `phase: "context-bloat"` with the parsed token figure.
#[test]
#[serial]
fn context_bloat_over_threshold_publishes() {
    let fx = setup();
    set_supervisor_config(&fx, "context_bloat_threshold_k = 200\n");
    let out = run_stuck_eval_full(
        &fx,
        "feat-cb",
        60,
        "",
        "",
        "",
        "still working\n/clear to save 250k tokens\n",
    );
    wait_for_bodies(&fx, 1, Duration::from_secs(5));
    fx.stop.store(true, Ordering::SeqCst);
    assert!(out.contains("stuck"), "expected stuck output, got: {out}");
    let bodies = fx.bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1, "expected one publish, got {bodies:?}");
    let v: serde_json::Value = serde_json::from_str(&bodies[0]).expect("valid json");
    assert_eq!(v["payload"]["phase"], "context-bloat");
    assert_eq!(
        v["payload"]["detail"]["tokens_k"], 250,
        "detail must carry the parsed token figure: {}",
        bodies[0]
    );
}

/// 4.2b — a clear hint below the threshold is NOT flagged.
#[test]
#[serial]
fn context_bloat_below_threshold_does_not_publish() {
    let fx = setup();
    set_supervisor_config(&fx, "context_bloat_threshold_k = 200\n");
    let out = run_stuck_eval_full(
        &fx,
        "feat-cb2",
        60,
        "",
        "",
        "",
        "still working\n/clear to save 100k tokens\n",
    );
    thread::sleep(Duration::from_millis(200));
    fx.stop.store(true, Ordering::SeqCst);
    assert!(
        out.contains("not-stuck"),
        "below-threshold bloat must be not-stuck, got: {out}"
    );
    assert!(
        fx.bodies.lock().unwrap().is_empty(),
        "below-threshold bloat must not publish"
    );
}

/// 4.3a — both counters unchanged past the window (no pane marker) publishes
/// `phase: "no-progress"`.
#[test]
#[serial]
fn no_progress_unchanged_past_window_publishes() {
    let fx = setup();
    // Prior snapshot at epoch 0 → unchanged_for far exceeds the ~1500s default.
    seed_progress(&fx, "feat-np", "5", "3", 0);
    let out = run_stuck_eval_full(&fx, "feat-np", 60, "5", "3", "", "thinking hard\n");
    wait_for_bodies(&fx, 1, Duration::from_secs(5));
    fx.stop.store(true, Ordering::SeqCst);
    assert!(out.contains("stuck"), "expected stuck output, got: {out}");
    let bodies = fx.bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1, "expected one publish, got {bodies:?}");
    let v: serde_json::Value = serde_json::from_str(&bodies[0]).expect("valid json");
    assert_eq!(v["payload"]["phase"], "no-progress");
    assert_eq!(v["payload"]["detail"]["checkbox_count"], "5");
    assert_eq!(v["payload"]["detail"]["commit_count"], "3");
}

/// 4.3b — movement in either counter is NOT no-progress.
#[test]
#[serial]
fn no_progress_counter_movement_does_not_publish() {
    let fx = setup();
    seed_progress(&fx, "feat-np2", "5", "3", 0);
    // Commit count advanced 3 → 4: movement clears the timer.
    let out = run_stuck_eval_full(&fx, "feat-np2", 60, "5", "4", "", "thinking hard\n");
    thread::sleep(Duration::from_millis(200));
    fx.stop.store(true, Ordering::SeqCst);
    assert!(
        out.contains("not-stuck"),
        "counter movement must be not-stuck, got: {out}"
    );
    assert!(
        fx.bodies.lock().unwrap().is_empty(),
        "counter movement must not publish"
    );
}

/// 4.3c — the first observation of an agent only records state; it never flags.
#[test]
#[serial]
fn no_progress_first_observation_only_records() {
    let fx = setup();
    // No prior snapshot on file.
    let out = run_stuck_eval_full(&fx, "feat-np3", 60, "5", "3", "", "thinking hard\n");
    thread::sleep(Duration::from_millis(200));
    fx.stop.store(true, Ordering::SeqCst);
    assert!(
        out.contains("not-stuck"),
        "first observation must be not-stuck, got: {out}"
    );
    assert!(
        fx.bodies.lock().unwrap().is_empty(),
        "first observation must not publish"
    );
    let progress = fs::read_to_string(fx.root.join(".git-paw/.sweep-progress"))
        .expect("first observation must record a snapshot");
    assert!(
        progress.contains("feat-np3\t5\t3\t"),
        "snapshot must record the current counts: {progress}"
    );
}

/// 4.4 — read-pane rule: a pane showing a permission marker is stuck-on-prompt,
/// NOT no-progress, even when the checkbox/commit counters are unchanged past
/// the window.
#[test]
#[serial]
fn permission_marker_is_stuck_on_prompt_not_no_progress() {
    let fx = setup();
    // Counters unchanged past the window would otherwise trip no-progress...
    seed_progress(&fx, "feat-pp", "5", "3", 0);
    // ...but the live pane shows a permission prompt, so the read-pane rule wins.
    run_stuck_eval_full(
        &fx,
        "feat-pp",
        60,
        "5",
        "3",
        "",
        "running the build\nDo you want to proceed?\n  1. Yes\n  2. No\n",
    );
    wait_for_bodies(&fx, 1, Duration::from_secs(5));
    fx.stop.store(true, Ordering::SeqCst);
    let bodies = fx.bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1, "expected one publish, got {bodies:?}");
    let v: serde_json::Value = serde_json::from_str(&bodies[0]).expect("valid json");
    assert_eq!(
        v["payload"]["phase"], "stuck-on-prompt",
        "a prompt-blocked agent must be stuck-on-prompt, never no-progress: {}",
        bodies[0]
    );
}

/// 4.5a — a supervisor-targeted block unanswered past the window publishes
/// `phase: "blocked-on-orchestrator"`.
#[test]
#[serial]
fn blocked_on_supervisor_past_window_publishes() {
    let fx = setup();
    // blocked_age 1200s > default 900s window.
    let out = run_stuck_eval_full(
        &fx,
        "feat-b",
        60,
        "",
        "",
        "1200",
        "waiting for the supervisor\n",
    );
    wait_for_bodies(&fx, 1, Duration::from_secs(5));
    fx.stop.store(true, Ordering::SeqCst);
    assert!(out.contains("stuck"), "expected stuck output, got: {out}");
    let bodies = fx.bodies.lock().unwrap();
    assert_eq!(bodies.len(), 1, "expected one publish, got {bodies:?}");
    let v: serde_json::Value = serde_json::from_str(&bodies[0]).expect("valid json");
    assert_eq!(v["payload"]["phase"], "blocked-on-orchestrator");
    assert_eq!(v["payload"]["detail"]["unanswered_for_seconds"], 1200);
}

/// 4.5b — a freshly-blocked agent (within the window) is NOT flagged.
#[test]
#[serial]
fn blocked_on_supervisor_fresh_does_not_publish() {
    let fx = setup();
    // blocked_age 30s < default 900s window.
    let out = run_stuck_eval_full(
        &fx,
        "feat-b2",
        60,
        "",
        "",
        "30",
        "waiting for the supervisor\n",
    );
    thread::sleep(Duration::from_millis(200));
    fx.stop.store(true, Ordering::SeqCst);
    assert!(
        out.contains("not-stuck"),
        "a fresh block must be not-stuck, got: {out}"
    );
    assert!(
        fx.bodies.lock().unwrap().is_empty(),
        "a fresh block must not publish"
    );
}

/// 4.6 — dedup: each shape publishes once per window per `(agent_id, shape)`
/// across repeated sweeps. Exercised for stream-timeout and no-progress.
#[test]
#[serial]
fn each_shape_dedups_per_agent_and_shape() {
    let fx = setup();

    // Stream-timeout: two identical sweeps → one publish, second deduped.
    let cap_st = "compiling\nRequest timed out\n";
    run_stuck_eval_full(&fx, "feat-d", 60, "", "", "", cap_st);
    run_stuck_eval_full(&fx, "feat-d", 60, "", "", "", cap_st);

    // No-progress: two identical sweeps (prior snapshot pinned old) → one
    // publish, second deduped. Different agent so the shape keys are isolated.
    seed_progress(&fx, "feat-d2", "7", "2", 0);
    run_stuck_eval_full(&fx, "feat-d2", 60, "7", "2", "", "thinking\n");
    run_stuck_eval_full(&fx, "feat-d2", 60, "7", "2", "", "thinking\n");

    wait_for_bodies(&fx, 2, Duration::from_secs(5));
    fx.stop.store(true, Ordering::SeqCst);
    assert_eq!(
        fx.bodies.lock().unwrap().len(),
        2,
        "each shape publishes exactly once per window: one stream-timeout + one no-progress"
    );
}

// ---------------------------------------------------------------------------
// stuck-detection-finished-idle: finished workers, silent dedup, pruning.
// ---------------------------------------------------------------------------

/// A Claude Code pane that finished its turn: the reply, then the idle input
/// box (rule, bare sigil line, rule) and the mode strip.
const IDLE_PANE: &str = "\u{23fa} Done. Final report written.\n\n\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\n> \n\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\n  ? for shortcuts\n";

/// The same CLI mid-turn: the spinner line sits above an input box that is
/// still drawn.
const BUSY_PANE: &str = "\u{273b} Thinking\u{2026} (esc to interrupt)\n\n\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\n> \n\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\n  ? for shortcuts\n";

/// Output of one helper run.
struct Run {
    stdout: String,
    stderr: String,
}

/// Runs `sweep.sh <args>` with the built binary on `PATH`, `capture` on
/// stdin, and no inherited `$TMUX`, so a run inside a live session never
/// reads that session's panes.
fn run_sweep(fx: &Fixture, args: &[&str], capture: &str) -> Run {
    let mut child = script_cmd::bash()
        .arg(&fx.sweep)
        .args(args)
        .current_dir(&fx.root)
        .env("PATH", resolved_path(true))
        .env_remove("TMUX")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn sweep.sh");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(capture.as_bytes())
        .unwrap();
    let out = child.wait_with_output().expect("wait");
    Run {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
    }
}

/// `stuck-eval` for an agent whose counters (5 checkboxes, 3 commits) match
/// a snapshot seeded long ago, so the no-progress window has passed.
fn eval_unchanged(fx: &Fixture, flags: &[&str], agent: &str, status: &str, capture: &str) -> Run {
    let mut args = vec!["stuck-eval"];
    args.extend_from_slice(flags);
    args.extend_from_slice(&[agent, "600", "5", "3", "", status]);
    run_sweep(fx, &args, capture)
}

/// The recorded publishes, parsed.
fn published(fx: &Fixture) -> Vec<serde_json::Value> {
    fx.bodies
        .lock()
        .unwrap()
        .iter()
        .map(|b| serde_json::from_str(b).expect("valid json"))
        .collect()
}

/// Settles the recorder: waits for `expected` publishes (or a short grace
/// period when none are expected), then stops it.
fn settle(fx: &Fixture, expected: usize) {
    if expected == 0 {
        thread::sleep(Duration::from_millis(200));
    } else {
        wait_for_bodies(fx, expected, Duration::from_secs(5));
    }
    fx.stop.store(true, Ordering::SeqCst);
}

/// Rewrites every `.sweep-stuck-dedup` timestamp to 0, as if each recorded
/// publish happened long before the current dedup window.
fn age_dedup_entries(fx: &Fixture) {
    let path = fx.root.join(".git-paw/.sweep-stuck-dedup");
    let mut aged = String::new();
    for line in fs::read_to_string(&path).expect("dedup file").lines() {
        let (key, _) = line.rsplit_once('\t').expect("agent, shape, time");
        aged.push_str(key);
        aged.push_str("\t0\n");
    }
    fs::write(&path, aged).expect("age dedup file");
}

#[test]
#[serial]
fn finished_agent_is_not_no_progress() {
    for status in ["done", "verified"] {
        let fx = setup();
        seed_progress(&fx, "feat-fin", "5", "3", 0);
        let run = eval_unchanged(&fx, &[], "feat-fin", status, IDLE_PANE);
        settle(&fx, 0);
        assert_eq!(
            run.stdout.trim(),
            "not-stuck: feat-fin (finished)",
            "{status}"
        );
        assert!(published(&fx).is_empty(), "{status}: nothing is published");
    }
}

#[test]
#[serial]
fn committed_idle_agent_is_finished_idle() {
    let fx = setup();
    seed_progress(&fx, "feat-ci", "5", "3", 0);
    eval_unchanged(&fx, &[], "feat-ci", "committed", IDLE_PANE);
    settle(&fx, 1);
    let bodies = published(&fx);
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    assert_eq!(bodies[0]["payload"]["phase"], "finished-idle");
    assert_eq!(bodies[0]["payload"]["status"], "committed");
}

#[test]
#[serial]
fn prompt_marker_wins_over_finished_idle() {
    let fx = setup();
    seed_progress(&fx, "feat-pm", "5", "3", 0);
    let capture = format!("Do you want to proceed?\n{IDLE_PANE}");
    eval_unchanged(&fx, &[], "feat-pm", "committed", &capture);
    settle(&fx, 1);
    let bodies = published(&fx);
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    assert_eq!(bodies[0]["payload"]["phase"], "stuck-on-prompt");
}

#[test]
#[serial]
fn committed_busy_agent_is_not_finished_idle() {
    let fx = setup();
    seed_progress(&fx, "feat-cb", "5", "3", 0);
    eval_unchanged(&fx, &[], "feat-cb", "committed", BUSY_PANE);
    settle(&fx, 1);
    let bodies = published(&fx);
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    assert_eq!(bodies[0]["payload"]["phase"], "no-progress");
}

#[test]
#[serial]
fn finished_idle_is_published_once() {
    let fx = setup();
    seed_progress(&fx, "feat-once", "5", "3", 0);
    eval_unchanged(&fx, &[], "feat-once", "committed", IDLE_PANE);
    wait_for_bodies(&fx, 1, Duration::from_secs(5));
    age_dedup_entries(&fx);
    eval_unchanged(&fx, &[], "feat-once", "committed", IDLE_PANE);
    settle(&fx, 0);
    assert_eq!(published(&fx).len(), 1, "one publish while nothing changes");
}

#[test]
#[serial]
fn finished_idle_rearms_after_counter_moves() {
    let fx = setup();
    seed_progress(&fx, "feat-re", "5", "2", 0);
    run_sweep(
        &fx,
        &["stuck-eval", "feat-re", "600", "5", "2", "", "committed"],
        IDLE_PANE,
    );
    wait_for_bodies(&fx, 1, Duration::from_secs(5));
    // A new commit (2 -> 3) ends the state; the snapshot restarts from it.
    eval_unchanged(&fx, &[], "feat-re", "committed", IDLE_PANE);
    // The new counts then sit unchanged past the window.
    seed_progress(&fx, "feat-re", "5", "3", 0);
    eval_unchanged(&fx, &[], "feat-re", "committed", IDLE_PANE);
    settle(&fx, 2);
    let phases: Vec<_> = published(&fx)
        .iter()
        .map(|b| b["payload"]["phase"].clone())
        .collect();
    assert_eq!(phases, ["finished-idle", "finished-idle"]);
}

#[test]
#[serial]
fn deduped_detection_prints_nothing() {
    let fx = setup();
    seed_progress(&fx, "feat-quiet", "5", "3", 0);
    eval_unchanged(&fx, &[], "feat-quiet", "", "thinking\n");
    let second = eval_unchanged(&fx, &[], "feat-quiet", "", "thinking\n");
    settle(&fx, 1);
    assert_eq!(published(&fx).len(), 1);
    assert!(
        !second.stdout.contains("feat-quiet"),
        "a deduped detection prints nothing, got: {}",
        second.stdout
    );
}

#[test]
#[serial]
fn verbose_reports_deduped_detection_on_stderr() {
    let fx = setup();
    seed_progress(&fx, "feat-loud", "5", "3", 0);
    eval_unchanged(&fx, &[], "feat-loud", "", "thinking\n");
    let second = eval_unchanged(&fx, &["--verbose"], "feat-loud", "", "thinking\n");
    settle(&fx, 1);
    assert!(!second.stdout.contains("feat-loud"), "{}", second.stdout);
    let lines: Vec<_> = second
        .stderr
        .lines()
        .filter(|l| l.contains("feat-loud"))
        .collect();
    assert_eq!(lines.len(), 1, "{}", second.stderr);
    assert!(lines[0].contains("no-progress"), "{}", lines[0]);
}

/// Writes a discovery file for a session no tmux server runs, listing
/// `agents` as its roster, so `detect-stuck` prunes and then finds no panes.
fn write_roster(fx: &Fixture, agents: &[&str]) {
    let roster: Vec<_> = agents
        .iter()
        .map(|a| serde_json::json!({ "branch_id": a, "worktree_path": fx.root.join(a) }))
        .collect();
    let dir = fx.root.join(".git-paw/sessions");
    fs::create_dir_all(&dir).expect("sessions dir");
    fs::write(
        dir.join("paw-fixture.json"),
        serde_json::json!({ "session_name": "paw-fixture-no-such-session", "agents": roster })
            .to_string(),
    )
    .expect("write roster");
}

#[test]
#[serial]
fn detect_stuck_prunes_progress_of_agents_not_in_roster() {
    let fx = setup();
    let progress = fx.root.join(".git-paw/.sweep-progress");
    fs::write(&progress, "feat-a\t1\t2\t100\nold-agent\t3\t4\t200\n").expect("seed");
    write_roster(&fx, &["feat-a"]);
    run_sweep(&fx, &["detect-stuck"], "");
    fx.stop.store(true, Ordering::SeqCst);
    assert_eq!(
        fs::read_to_string(&progress).expect("progress"),
        "feat-a\t1\t2\t100\n"
    );
}

#[test]
#[serial]
fn detect_stuck_keeps_progress_without_roster() {
    let fx = setup();
    let progress = fx.root.join(".git-paw/.sweep-progress");
    let before = "feat-a\t1\t2\t100\nold-agent\t3\t4\t200\n";
    fs::write(&progress, before).expect("seed");
    write_roster(&fx, &[]);
    run_sweep(&fx, &["detect-stuck"], "");
    fx.stop.store(true, Ordering::SeqCst);
    assert_eq!(fs::read_to_string(&progress).expect("progress"), before);
}
