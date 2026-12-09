//! The per-CLI conformance suite (`cli-support-matrix`): every fixture set
//! under `tests/fixtures/clis/<binary>/<version>/` is loaded and replayed
//! offline through git-paw's own decisions, and the cases `sweep.sh` also
//! reads are replayed through the helper, which must agree.
//!
//! The loader and judge rules are exercised on synthetic tempdir trees, so
//! each rule fails loudly even before real captures exist.

#[path = "helpers/conformance.rs"]
mod conformance;
#[path = "helpers/packages.rs"]
mod packages;
#[path = "helpers/script_cmd.rs"]
mod script_cmd;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use conformance::{CaseKind, FixtureSet, judge, load_all, load_fixture_set, read_screen};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Synthetic fixture trees
// ---------------------------------------------------------------------------

const IDLE: &str = "╭───╮\n│ > \n╰───╯\n  ? for shortcuts\n";
const PROMPT_ONCE: &str = "Bash command\n  git status\nDo you want to proceed?\n❯ 1. Yes\n  2. Yes, and don't ask again for git status in this project\n  3. No\n  Esc to cancel\n";
const PROMPT_DURABLE: &str = "Bash command\n  git status\nDo you want to proceed?\n❯ 1. Yes, and don't ask again for git status in this project\n  2. No\n  Esc to cancel\n";

/// Writes `<root>/<cli>/<version>/` with `manifest` and `files`.
fn write_set(
    root: &Path,
    cli: &str,
    version: &str,
    manifest: &str,
    files: &[(&str, &str)],
) -> PathBuf {
    let dir = root.join(cli).join(version);
    fs::create_dir_all(&dir).expect("mk fixture dir");
    fs::write(dir.join("manifest.toml"), manifest).expect("write manifest");
    for (name, body) in files {
        fs::write(dir.join(name), body).expect("write case");
    }
    dir
}

fn header(cli: &str, version: &str) -> String {
    format!("format = 1\ncli = \"{cli}\"\nversion = \"{version}\"\ncaptured_on = \"2026-12-09\"\n")
}

fn case(name: &str, step: &str, kind: &str, file: &str, reviewed: bool, expect: &str) -> String {
    format!(
        "\n[[case]]\nname = \"{name}\"\nstep = \"{step}\"\nkind = \"{kind}\"\nfile = \"{file}\"\nreviewed = {reviewed}\nexpect = {{ {expect} }}\n"
    )
}

/// Spec scenario "A well-formed fixture set loads".
#[test]
fn a_well_formed_fixture_set_loads() {
    let tmp = TempDir::new().unwrap();
    let manifest = format!(
        "{}{}{}",
        header("claude", "9.9.9"),
        case(
            "idle",
            "readiness",
            "screen",
            "idle.txt",
            true,
            "readiness = \"ready\""
        ),
        case(
            "banner",
            "detection",
            "text",
            "banner.txt",
            true,
            "version = \"9.9.9\""
        ),
    );
    let dir = write_set(
        tmp.path(),
        "claude",
        "9.9.9",
        &manifest,
        &[("idle.txt", IDLE), ("banner.txt", "9.9.9 (Claude Code)\n")],
    );
    let set = load_fixture_set(&dir).expect("loads");
    assert_eq!(set.manifest.cases.len(), 2);
    let failures = judge(&set);
    assert!(
        failures.is_empty(),
        "both cases replay green:\n{}",
        conformance::report(&failures)
    );
}

/// Spec scenario "An unknown step id is rejected".
#[test]
fn an_unknown_step_id_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let manifest = format!(
        "{}{}",
        header("claude", "9.9.9"),
        case("idle", "launching", "screen", "idle.txt", true, "")
    );
    let dir = write_set(
        tmp.path(),
        "claude",
        "9.9.9",
        &manifest,
        &[("idle.txt", IDLE)],
    );
    let err = load_fixture_set(&dir).expect_err("unknown step rejected");
    assert!(
        err.contains("manifest.toml") && err.contains("launching"),
        "{err}"
    );
}

/// Spec scenario "An orphan case file is rejected".
#[test]
fn an_orphan_case_file_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let manifest = format!(
        "{}{}",
        header("claude", "9.9.9"),
        case("idle", "readiness", "screen", "idle.txt", true, "")
    );
    let dir = write_set(
        tmp.path(),
        "claude",
        "9.9.9",
        &manifest,
        &[("idle.txt", IDLE), ("stray.txt", "left over")],
    );
    let err = load_fixture_set(&dir).expect_err("orphan rejected");
    assert!(err.contains("stray.txt"), "{err}");
}

/// The other load rules: unknown key, mismatched directory, missing file.
#[test]
fn malformed_manifests_are_rejected() {
    let tmp = TempDir::new().unwrap();
    let unknown_key = format!("{}colour = \"red\"\n", header("claude", "1.0.0"));
    let dir = write_set(tmp.path(), "claude", "1.0.0", &unknown_key, &[]);
    assert!(load_fixture_set(&dir).unwrap_err().contains("colour"));

    let wrong_version = header("claude", "1.0.1");
    let dir = write_set(tmp.path(), "claude", "1.0.2", &wrong_version, &[]);
    assert!(load_fixture_set(&dir).unwrap_err().contains("1.0.1"));

    let missing = format!(
        "{}{}",
        header("claude", "1.0.3"),
        case("idle", "readiness", "screen", "gone.txt", true, "")
    );
    let dir = write_set(tmp.path(), "claude", "1.0.3", &missing, &[]);
    assert!(load_fixture_set(&dir).unwrap_err().contains("gone.txt"));
}

/// Spec scenario "A mismatch names the fixture, key, and values".
#[test]
fn a_mismatch_names_the_fixture_key_and_values() {
    let tmp = TempDir::new().unwrap();
    let manifest = format!(
        "{}{}",
        header("claude", "9.9.9"),
        case(
            "blank",
            "readiness",
            "screen",
            "blank.txt",
            true,
            "readiness = \"ready\""
        )
    );
    let dir = write_set(
        tmp.path(),
        "claude",
        "9.9.9",
        &manifest,
        &[("blank.txt", "loading…\n")],
    );
    let failures = judge(&load_fixture_set(&dir).unwrap());
    assert_eq!(failures.len(), 1, "{failures:?}");
    let f = &failures[0];
    for part in [
        "claude/9.9.9",
        "blank",
        "readiness",
        "'ready'",
        "'indeterminate'",
    ] {
        assert!(f.contains(part), "failure must name {part}: {f}");
    }
}

/// Spec scenario "A durable option 1 is not an answer-once".
#[test]
fn a_durable_option_one_is_not_an_answer_once() {
    let tmp = TempDir::new().unwrap();
    let manifest = format!(
        "{}{}",
        header("claude", "9.9.9"),
        case(
            "durable",
            "approval",
            "screen",
            "durable.txt",
            true,
            "option_one = \"durable\""
        )
    );
    let dir = write_set(
        tmp.path(),
        "claude",
        "9.9.9",
        &manifest,
        &[("durable.txt", PROMPT_DURABLE)],
    );
    let set = load_fixture_set(&dir).unwrap();
    assert!(judge(&set).is_empty(), "{:?}", judge(&set));
    assert_eq!(
        read_screen("claude", PROMPT_DURABLE).option_one.word(),
        "durable"
    );
}

/// Spec scenario "An unreviewed case fails the suite".
#[test]
fn an_unreviewed_case_fails_the_suite() {
    let tmp = TempDir::new().unwrap();
    let manifest = format!(
        "{}{}",
        header("claude", "9.9.9"),
        case(
            "idle",
            "readiness",
            "screen",
            "idle.txt",
            false,
            "readiness = \"ready\""
        )
    );
    let dir = write_set(
        tmp.path(),
        "claude",
        "9.9.9",
        &manifest,
        &[("idle.txt", IDLE)],
    );
    let failures = judge(&load_fixture_set(&dir).unwrap());
    assert!(
        failures
            .iter()
            .any(|f| f.contains("'idle'") && f.contains("unreviewed")),
        "{failures:?}"
    );
}

/// Spec scenario "A known gap that starts passing fails the suite", and its
/// converse: a known gap that still fails is accepted.
#[test]
fn a_known_gap_that_starts_passing_fails_the_suite() {
    let tmp = TempDir::new().unwrap();
    let body = |expect: &str| {
        format!(
            "{}{}known_gap = \"readiness not read\"\n",
            header("claude", "9.9.9"),
            case("idle", "readiness", "screen", "idle.txt", true, expect)
        )
    };
    let dir = write_set(
        tmp.path(),
        "claude",
        "9.9.9",
        &body("readiness = \"ready\""),
        &[("idle.txt", IDLE)],
    );
    let failures = judge(&load_fixture_set(&dir).unwrap());
    assert!(
        failures.iter().any(|f| f.contains("clear its known_gap")),
        "{failures:?}"
    );

    let still_failing = body("readiness = \"ready\"").replace("9.9.9", "9.9.8");
    let dir = write_set(
        tmp.path(),
        "claude",
        "9.9.8",
        &still_failing,
        &[("idle.txt", "loading…\n")],
    );
    assert!(judge(&load_fixture_set(&dir).unwrap()).is_empty());
}

/// Text and process cases are read by their step's decision.
#[test]
fn text_and_process_cases_use_their_step_decision() {
    let tmp = TempDir::new().unwrap();
    let manifest = format!(
        "{}{}{}{}",
        header("claude", "9.9.9"),
        case(
            "help",
            "headless",
            "text",
            "help.txt",
            true,
            "flags = \"present\""
        ),
        case(
            "help-old",
            "resume",
            "text",
            "help-old.txt",
            true,
            "flags = \"missing: --session-id\""
        ),
        case(
            "exited",
            "exit",
            "process",
            "exited.txt",
            true,
            "alive = false"
        ),
    );
    let dir = write_set(
        tmp.path(),
        "claude",
        "9.9.9",
        &manifest,
        &[
            ("help.txt", "  -p, --print  Print response and exit\n"),
            ("help-old.txt", "  -r, --resume  Resume a conversation\n"),
            ("exited.txt", "zsh\n"),
        ],
    );
    let set = load_fixture_set(&dir).unwrap();
    assert!(
        judge(&set).is_empty(),
        "{}",
        conformance::report(&judge(&set))
    );
}

// ---------------------------------------------------------------------------
// The committed fixtures
// ---------------------------------------------------------------------------

/// Spec scenario "Replay needs no CLI, multiplexer, or network": every
/// committed fixture set is replayed in-process through pure readings, which
/// spawn no process, so no CLI binary, tmux or network is ever reached.
#[test]
fn committed_fixtures_replay_offline() {
    let sets = load_all(&conformance::fixture_root())
        .unwrap_or_else(|errs| panic!("fixtures fail to load:\n{}", conformance::report(&errs)));
    let failures: Vec<String> = sets.iter().flat_map(judge).collect();
    assert!(
        failures.is_empty(),
        "conformance failures:\n{}",
        conformance::report(&failures)
    );
}

/// Spec scenario "An older version keeps replaying": the walk visits every
/// version directory of a CLI, not only the newest.
#[test]
fn an_older_version_keeps_replaying() {
    let tmp = TempDir::new().unwrap();
    for v in ["1.3.0", "1.4.0"] {
        let manifest = format!(
            "{}{}",
            header("claude", v),
            case(
                "idle",
                "readiness",
                "screen",
                "idle.txt",
                true,
                "readiness = \"ready\""
            )
        );
        write_set(tmp.path(), "claude", v, &manifest, &[("idle.txt", IDLE)]);
    }
    let sets = load_all(tmp.path()).expect("loads");
    let versions: Vec<&str> = sets.iter().map(|s| s.manifest.version.as_str()).collect();
    assert_eq!(versions, ["1.3.0", "1.4.0"]);
}

// ---------------------------------------------------------------------------
// Helper parity through sweep.sh
// ---------------------------------------------------------------------------

fn chmod_exec(path: &Path) {
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap();
}

fn git(dir: &Path, args: &[&str]) {
    Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("git");
}

/// A repository with `sweep.sh` installed, a session file naming one agent
/// at pane 2 running `cli`, and a broker config pointing at `port`.
fn helper_repo(cli: &str, port: u16) -> (TempDir, PathBuf) {
    let repo = TempDir::new().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    git(repo.path(), &["config", "user.email", "t@e.st"]);
    git(repo.path(), &["config", "user.name", "Test"]);
    fs::write(repo.path().join("README.md"), "x").unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-q", "-m", "init"]);
    let sweep = packages::install_helper("sweep.sh", &repo.path().join(".git-paw/scripts"));
    fs::write(
        repo.path().join(".git-paw/config.toml"),
        format!("default_cli = \"{cli}\"\n[broker]\nenabled = true\nport = {port}\n"),
    )
    .unwrap();
    let sessions = repo.path().join(".git-paw/sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::write(
        sessions.join("paw-conformance.json"),
        format!(
            "{{\"session_name\": \"paw-conformance\", \"agents\": [{{\"agent_id\": \"feat-x\", \"pane_index\": 2, \"cli\": \"{cli}\"}}]}}"
        ),
    )
    .unwrap();
    (repo, sweep)
}

fn path_with(first: &Path) -> String {
    format!(
        "{}:{}:{}",
        first.display(),
        assert_cmd::cargo::cargo_bin("git-paw")
            .parent()
            .unwrap()
            .display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

/// The keystrokes `sweep.sh approve 2` sends against a stand-in `tmux` that
/// serves `capture` and records every `send-keys`.
fn helper_approve_keys(cli: &str, capture: &str) -> Vec<String> {
    let (repo, sweep) = helper_repo(cli, 9);
    let bin = repo.path().join("fakebin");
    fs::create_dir_all(&bin).unwrap();
    let tmux = bin.join("tmux");
    fs::write(
        &tmux,
        "#!/bin/sh\necho \"$*\" >> \"${FAKE_TMUX_LOG}\"\ncase \"$1\" in\n  capture-pane) cat \"${FAKE_TMUX_CAPTURE}\" ;;\nesac\nexit 0\n",
    )
    .unwrap();
    chmod_exec(&tmux);
    let cap = repo.path().join("capture.txt");
    fs::write(&cap, capture).unwrap();
    let log = repo.path().join("tmux.log");
    fs::write(&log, "").unwrap();
    script_cmd::bash()
        .arg(&sweep)
        .args(["approve", "2"])
        .current_dir(repo.path())
        .env("PATH", path_with(&bin))
        .env("FAKE_TMUX_LOG", &log)
        .env("FAKE_TMUX_CAPTURE", &cap)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .output()
        .expect("run sweep.sh approve");
    fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.starts_with("send-keys"))
        .filter_map(|l| l.rsplit(' ').next().map(str::to_string))
        .collect()
}

/// A localhost stand-in broker recording every `POST /publish` body.
fn publish_recorder() -> (u16, Arc<Mutex<Vec<String>>>, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let (b, s) = (Arc::clone(&bodies), Arc::clone(&stop));
    thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        while !s.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut sock, _)) => {
                    sock.set_nonblocking(false).ok();
                    sock.set_read_timeout(Some(Duration::from_millis(500))).ok();
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while let Ok(n) = sock.read(&mut chunk) {
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if n < chunk.len() {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&buf).to_string();
                    if req.starts_with("POST")
                        && let Some(i) = req.find("\r\n\r\n")
                    {
                        b.lock().unwrap().push(req[i + 4..].to_string());
                    }
                    let body = r#"{"agents":[]}"#;
                    let _ = sock.write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                }
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }
    });
    (port, bodies, stop)
}

/// The pane-marker stuck shape `sweep.sh stuck-eval` reads from `capture`:
/// `stream-timeout`, `paste-buffer`, `permission` or `none`.
fn helper_stuck_reading(cli: &str, capture: &str) -> String {
    let (port, bodies, stop) = publish_recorder();
    let (repo, sweep) = helper_repo(cli, port);
    let mut child = script_cmd::bash()
        .arg(&sweep)
        .args(["stuck-eval", "feat-x", "100000"])
        .current_dir(repo.path())
        .env("PATH", path_with(Path::new("/nonexistent")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stuck-eval");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(capture.as_bytes())
        .unwrap();
    child.wait_with_output().expect("stuck-eval");
    stop.store(true, Ordering::SeqCst);
    let published = bodies.lock().unwrap().clone();
    let Some(body) = published.first() else {
        return "none".to_string();
    };
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let p = &v["payload"];
    match p["phase"].as_str() {
        Some("stuck-stream-timeout") => "stream-timeout".to_string(),
        Some("stuck-on-prompt") => p["detail"]["variant"]
            .as_str()
            .unwrap_or("none")
            .to_string(),
        _ => "none".to_string(),
    }
}

/// Every reviewed case of `sets` that the helper also reads, judged against
/// the compiled reading.
fn helper_disagreements(sets: &[FixtureSet]) -> Vec<String> {
    let mut out = Vec::new();
    for set in sets {
        let cli = &set.manifest.cli;
        for case in set
            .manifest
            .cases
            .iter()
            .filter(|c| c.reviewed && c.kind == CaseKind::Screen)
        {
            let capture = set.case_text(case);
            let compiled = read_screen(cli, &capture);
            if case.expect.contains_key("stuck") {
                let compiled_stuck = compiled.stuck.unwrap_or("none");
                let helper = helper_stuck_reading(cli, &capture);
                if helper != compiled_stuck {
                    out.push(format!(
                        "{}: case '{}': stuck reading differs: compiled '{compiled_stuck}', sweep.sh '{helper}'",
                        set.label(),
                        case.name
                    ));
                }
            }
            if case.step == "approval" {
                let want: Vec<String> =
                    if compiled.live_prompt && compiled.option_one.word() == "once" {
                        vec!["1".to_string(), "Enter".to_string()]
                    } else {
                        Vec::new()
                    };
                let sent = helper_approve_keys(cli, &capture);
                if sent != want {
                    out.push(format!(
                        "{}: case '{}': approve guard sent {sent:?}, compiled option-1 reading '{}' expects {want:?}",
                        set.label(),
                        case.name,
                        compiled.option_one.word()
                    ));
                }
            }
        }
    }
    out
}

/// Spec scenario "The approve guard must agree on option 1": on a live
/// prompt reading `once`, the stand-in terminal records `1` then `Enter`.
#[test]
fn the_approve_guard_must_agree_on_option_one() {
    assert_eq!(read_screen("claude", PROMPT_ONCE).option_one.word(), "once");
    assert_eq!(helper_approve_keys("claude", PROMPT_ONCE), ["1", "Enter"]);
    assert!(helper_approve_keys("claude", PROMPT_DURABLE).is_empty());
}

/// Spec scenario "The helper's stuck reading must agree": the comparison
/// names the case and both readings when they differ, and agrees on the
/// shapes both read.
#[test]
fn the_helpers_stuck_reading_must_agree() {
    let tmp = TempDir::new().unwrap();
    let manifest = format!(
        "{}{}{}",
        header("claude", "9.9.9"),
        case(
            "stream",
            "prompt-shapes",
            "screen",
            "stream.txt",
            true,
            "stuck = \"stream-timeout\""
        ),
        case(
            "prompt",
            "approval",
            "screen",
            "prompt.txt",
            true,
            "stuck = \"permission\""
        ),
    );
    let dir = write_set(
        tmp.path(),
        "claude",
        "9.9.9",
        &manifest,
        &[
            (
                "stream.txt",
                "  ⏺ Bash(cargo test)\n  ⎿ stream error: connection reset\n",
            ),
            ("prompt.txt", PROMPT_ONCE),
        ],
    );
    let set = load_fixture_set(&dir).unwrap();
    let found = helper_disagreements(std::slice::from_ref(&set));
    assert!(found.is_empty(), "{}", conformance::report(&found));

    // A shape only the helper reads: a disagreement names both readings.
    let compiled = read_screen("claude", "plain text\n")
        .stuck
        .unwrap_or("none");
    let helper = helper_stuck_reading("claude", "plain text\n");
    assert_eq!(
        compiled, helper,
        "a screen with no shape reads none on both sides"
    );
}

/// The committed fixtures' helper-read cases agree with the compiled reading.
#[test]
fn committed_fixtures_agree_with_the_helper() {
    let sets = load_all(&conformance::fixture_root()).unwrap_or_default();
    let found = helper_disagreements(&sets);
    assert!(found.is_empty(), "{}", conformance::report(&found));
}

/// Captures awaiting review live under `tests/fixtures/clis-pending/`, which
/// the conformance walk does not count as evidence. They must still load,
/// and git-paw's reading must match their pre-filled expectations, so a
/// reviewer starts from a consistent set.
#[test]
fn pending_fixtures_load_and_match_their_expectations() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/clis-pending");
    let sets = load_all(&root).unwrap_or_else(|errs| panic!("{}", conformance::report(&errs)));
    let mut found = Vec::new();
    for set in &sets {
        for case in &set.manifest.cases {
            match conformance::mismatches(set, case) {
                Ok(m) if case.known_gap.is_none() => found.extend(m),
                Ok(_) => {}
                Err(e) => found.push(e),
            }
        }
    }
    assert!(found.is_empty(), "{}", conformance::report(&found));
}
