//! `broker-agent-helper` "Root-side helper verbs carry the authority
//! credential", against a live broker: `sweep.sh verified`, `conflict-ack`
//! and `feedback-gate` fetch the credential through `git paw __authority`
//! and send it as `X-Paw-Authority`.
//!
//! The broker is started holding a known credential; the session file under a
//! temp `HOME` carries the credential `git paw __authority` will print, and the
//! built `git-paw` binary is put first on `PATH` so `git paw` resolves to it.
//! A request is accepted (202) only when its header equals the broker's
//! credential, so an accepted publish proves the header carried it.

#[path = "helpers/packages.rs"]
mod packages;

#[path = "helpers/script_cmd.rs"]
mod script_cmd;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::SystemTime;

use git_paw::broker::{BrokerHandle, BrokerState, start_broker};
use git_paw::config::BrokerConfig;
use git_paw::session::{Session, SessionMode, SessionStatus, save_session_in};
use tempfile::TempDir;

const CREDENTIAL: &str = "5ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7";

fn shell_tools_available() -> bool {
    ["bash", "curl", "git", "python3"]
        .iter()
        .all(|tool| which::which(tool).is_ok())
}

/// Starts a loopback broker holding [`CREDENTIAL`] on a free port.
fn spawn_broker() -> (BrokerHandle, String, u16) {
    let mut attempts = 0;
    loop {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("bind ephemeral port")
            .local_addr()
            .expect("local addr")
            .port();
        let config = BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        };
        let state = BrokerState::new(None).with_authority(Some(CREDENTIAL.to_string()));
        match start_broker(&config, state, Vec::new()) {
            Ok(handle) => return (handle, format!("http://127.0.0.1:{port}"), port),
            Err(_) if attempts < 10 => attempts += 1,
            Err(e) => panic!("failed to start test broker: {e}"),
        }
    }
}

/// A throwaway repository wired to the broker on `port`, with the bundled
/// helpers under `.git-paw/scripts/`. Returns its canonical root.
fn fixture_repo(dir: &Path, port: u16) -> PathBuf {
    let run = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    };
    run(&["init", "-q", "--initial-branch=main"]);
    run(&["config", "user.email", "fixture@example.invalid"]);
    run(&["config", "user.name", "fixture"]);

    let paw = dir.join(".git-paw");
    fs::create_dir_all(paw.join("scripts")).expect("create .git-paw/scripts");
    fs::write(
        paw.join("config.toml"),
        format!("[broker]\nenabled = true\nport = {port}\nbind = \"127.0.0.1\"\n"),
    )
    .expect("write config.toml");
    packages::install_package("coordination", &paw.join("scripts"));
    packages::install_package("orchestrator", &paw.join("scripts"));
    fs::write(dir.join("seed.txt"), "seed\n").expect("write seed");
    run(&["add", "seed.txt"]);
    run(&["commit", "-q", "-m", "seed"]);
    git_paw::git::validate_repo(dir).expect("validate repo")
}

/// Saves the repository's session, carrying `credential`, under `home`.
fn save_session(home: &Path, repo: &Path, port: u16, credential: Option<&str>) {
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    };
    let session = Session {
        session_name: git_paw::domain::SessionName::from_recorded(
            "paw-sweep-authority".to_string(),
        ),
        repo_path: repo.to_path_buf(),
        project_name: "sweep-authority".to_string(),
        created_at: SystemTime::UNIX_EPOCH,
        status: SessionStatus::Active,
        worktrees: Vec::new(),
        broker_port: Some(port),
        broker_bind: Some("127.0.0.1".to_string()),
        broker_log_path: None,
        mode: SessionMode::Bare,
        dashboard_pane: None,
        layout: None,
        broker_authority: credential.map(str::to_string),
        grid: None,
        orchestrator_invocations: Vec::new(),
        ..git_paw::session::test_support::session()
    };
    save_session_in(&session, &dir).expect("save session");
}

/// Runs `sweep.sh args` at `repo` with `HOME` at `home` and the built binary
/// first on `PATH`.
fn sweep(repo: &Path, home: &Path, args: &[&str]) -> Output {
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_git-paw"))
        .parent()
        .expect("binary dir")
        .to_path_buf();
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    script_cmd::bash()
        .arg(".git-paw/scripts/sweep.sh")
        .args(args)
        .current_dir(repo)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env("PATH", path)
        .output()
        .expect("run sweep.sh")
}

/// POSTs an `agent.status` for `agent` so it has an inbox.
fn register(url: &str, agent: &str) {
    let body = format!(
        r#"{{"type":"agent.status","agent_id":"{agent}","payload":{{"status":"working","modified_files":[]}}}}"#
    );
    let out = Command::new("curl")
        .args(["-sS", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST"])
        .arg(format!("{url}/publish"))
        .args(["-H", "Content-Type: application/json", "-d", &body])
        .output()
        .expect("curl");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "202");
}

/// The JSON messages in `agent`'s inbox.
fn inbox(url: &str, agent: &str) -> Vec<serde_json::Value> {
    let out = Command::new("curl")
        .args(["-sS", &format!("{url}/messages/{agent}?since=0")])
        .output()
        .expect("curl");
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("messages response is JSON");
    json["messages"].as_array().cloned().unwrap_or_default()
}

fn combined(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Scenario: sweep.sh verified sends the header — accepted, delivered, and
/// the credential is never printed.
#[test]
fn sweep_verified_sends_the_authority_header() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));
    register(&url, "feat-xx");

    let out = sweep(
        &repo,
        home.path(),
        &["verified", "--sha", "abc123", "feat-xx", "all gates green"],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert!(!combined(&out).contains(CREDENTIAL), "credential leaked");
    assert!(
        inbox(&url, "feat-xx")
            .iter()
            .any(|m| m["type"] == "agent.verified"),
        "the verified message must be delivered"
    );
}

/// Scenario: sweep.sh conflict-ack sends the header — both acknowledgements
/// accepted and delivered.
#[test]
fn sweep_conflict_ack_sends_the_authority_header() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));
    register(&url, "feat-xx");
    register(&url, "feat-yy");

    let out = sweep(
        &repo,
        home.path(),
        &["conflict-ack", "feat-xx", "feat-yy", "src/lib.rs"],
    );
    assert!(out.status.success(), "{}", combined(&out));
    for agent in ["feat-xx", "feat-yy"] {
        assert!(
            inbox(&url, agent)
                .iter()
                .any(|m| m["type"] == "agent.feedback"
                    && m["payload"]["errors"][0]
                        .as_str()
                        .is_some_and(|e| e.starts_with("[conflict-ack]"))),
            "{agent} must receive the acknowledgement"
        );
    }
}

/// `sweep.sh feedback-gate` also carries the header.
#[test]
fn sweep_feedback_gate_sends_the_authority_header() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));
    register(&url, "feat-xx");

    let out = sweep(
        &repo,
        home.path(),
        &["feedback-gate", "feat-xx", "testing", "two failures"],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert!(
        inbox(&url, "feat-xx")
            .iter()
            .any(|m| m["type"] == "agent.feedback")
    );
}

/// A session credential that is not the broker's is refused: the verb exits
/// non-zero with the broker's error and nothing is delivered.
#[test]
fn sweep_verified_with_a_wrong_credential_is_refused() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some("not-the-credential"));
    register(&url, "feat-xx");

    let out = sweep(
        &repo,
        home.path(),
        &["verified", "--sha", "abc123", "feat-xx", "nope"],
    );
    assert_eq!(out.status.code(), Some(1), "{}", combined(&out));
    assert!(combined(&out).contains("authority required"));
    assert!(
        !inbox(&url, "feat-xx")
            .iter()
            .any(|m| m["type"] == "agent.verified")
    );
}

/// Without a session credential `git paw __authority` fails, and the verb
/// exits non-zero without publishing.
#[test]
fn sweep_verified_without_a_credential_publishes_nothing() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    register(&url, "feat-xx");

    let out = sweep(
        &repo,
        home.path(),
        &["verified", "--sha", "abc123", "feat-xx", "nope"],
    );
    assert_eq!(out.status.code(), Some(1), "{}", combined(&out));
    assert!(combined(&out).contains("git paw start"));
    assert!(
        !inbox(&url, "feat-xx")
            .iter()
            .any(|m| m["type"] == "agent.verified")
    );
}

/// Runs the helper `script` (`sweep.sh` / `broker.sh`) like [`sweep`], with
/// `GIT_PAW_DELEGATE` set to `delegate` when given.
fn helper_in_delegate(
    repo: &Path,
    home: &Path,
    script: &str,
    args: &[&str],
    delegate: Option<&str>,
) -> Output {
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_git-paw"))
        .parent()
        .expect("binary dir")
        .to_path_buf();
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut cmd = script_cmd::bash();
    cmd.arg(format!(".git-paw/scripts/{script}"))
        .args(args)
        .current_dir(repo)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("GIT_PAW_DELEGATE")
        .env("PATH", path);
    if let Some(run) = delegate {
        cmd.env("GIT_PAW_DELEGATE", run);
    }
    cmd.output().expect("run helper")
}

/// The broker's whole log, as text.
fn broker_log(url: &str) -> String {
    let out = Command::new("curl")
        .args(["-sS", &format!("{url}/log?since=0")])
        .output()
        .expect("curl");
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// Scenario "A delegate cannot publish a verdict through the helper": inside
/// a delegate run `sweep.sh verified` fails and the broker records no
/// `agent.verified`, even with a session credential available.
#[test]
fn a_delegate_cannot_publish_a_verdict_through_the_helper() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));
    register(&url, "feat-x");

    let out = helper_in_delegate(
        &repo,
        home.path(),
        "sweep.sh",
        &["verified", "feat-x", "all gates green"],
        Some("spec-audit"),
    );
    assert!(!out.status.success(), "{}", combined(&out));
    assert!(!combined(&out).contains(CREDENTIAL), "credential leaked");
    assert!(
        !inbox(&url, "feat-x")
            .iter()
            .any(|m| m["type"] == "agent.verified"),
        "no verdict may reach the broker"
    );
}

/// Scenario "sweep.sh publishes nothing inside a delegate run".
#[test]
fn sweep_sh_publishes_nothing_inside_a_delegate_run() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));

    let out = helper_in_delegate(
        &repo,
        home.path(),
        "sweep.sh",
        &["learn", "DELEGATE-LEARNING-BODY"],
        Some("spec-auditor"),
    );
    assert!(!out.status.success(), "{}", combined(&out));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("delegate run"),
        "{}",
        combined(&out)
    );
    assert!(
        !broker_log(&url).contains("DELEGATE-LEARNING-BODY"),
        "no learning may reach the broker"
    );
}

/// Scenarios "broker.sh publishes nothing inside a delegate run" and "The
/// helpers are unaffected outside a delegate run".
#[test]
fn broker_sh_refuses_inside_a_delegate_run_and_publishes_outside_one() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));

    let refused = helper_in_delegate(
        &repo,
        home.path(),
        "broker.sh",
        &["--agent", "feat-x", "status", "working"],
        Some("explorer"),
    );
    assert!(!refused.status.success(), "{}", combined(&refused));
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("delegate run"),
        "{}",
        combined(&refused)
    );
    assert!(
        !broker_log(&url).contains("feat-x"),
        "nothing may be recorded for feat-x"
    );

    let published = helper_in_delegate(
        &repo,
        home.path(),
        "broker.sh",
        &["--agent", "feat-x", "status", "working"],
        None,
    );
    assert!(published.status.success(), "{}", combined(&published));
    assert!(
        broker_log(&url).contains("feat-x"),
        "outside a delegate run the status is published as before"
    );
}

// -- verification-lifecycle: broker-agent-helper "sweep.sh verified and
//    advanced-main send the tips they mean" and "sweep.sh freeze marks a
//    branch under verification" --

/// Adds a linked worktree on branch `feat/xx` (agent id `feat-xx`) with one
/// commit of its own; returns its path, linked gitdir and HEAD.
fn agent_worktree(repo: &Path, parent: &Path) -> (PathBuf, PathBuf, String) {
    let wt = parent.join("feat-xx");
    let git = |dir: &Path, args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .expect("run git");
        assert!(out.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(
        repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/xx",
            wt.to_str().unwrap(),
        ],
    );
    fs::write(wt.join("work.txt"), "work\n").expect("write work");
    git(&wt, &["add", "work.txt"]);
    git(&wt, &["commit", "-q", "-m", "work"]);
    let gitdir = PathBuf::from(git(&wt, &["rev-parse", "--absolute-git-dir"]));
    let head = git(&wt, &["rev-parse", "HEAD"]);
    (wt, gitdir, head)
}

/// Scenario: verified carries the worktree tip.
#[test]
fn sweep_verified_carries_the_worktree_tip() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let wts = TempDir::new().expect("worktrees");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));
    let (_wt, _gd, head) = agent_worktree(&repo, wts.path());
    register(&url, "feat-xx");

    let out = sweep(
        &repo,
        home.path(),
        &["verified", "feat-xx", "all gates pass"],
    );

    assert!(out.status.success(), "{}", combined(&out));
    let verified: Vec<_> = inbox(&url, "feat-xx")
        .into_iter()
        .filter(|m| m["type"] == "agent.verified")
        .collect();
    assert_eq!(verified.len(), 1);
    assert_eq!(verified[0]["payload"]["sha"], head.as_str());
}

/// A verified for an agent with no worktree and no `--sha` exits non-zero
/// without publishing.
#[test]
fn sweep_verified_without_a_resolvable_tip_publishes_nothing() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));
    register(&url, "feat-xx");

    let out = sweep(&repo, home.path(), &["verified", "feat-xx", "ok"]);

    assert_eq!(out.status.code(), Some(2), "{}", combined(&out));
    assert!(
        !inbox(&url, "feat-xx")
            .iter()
            .any(|m| m["type"] == "agent.verified")
    );
}

/// Scenario: Freeze then verify — the marker holds the tip between the two
/// commands and is gone afterwards; feedback-gate lifts it the same way.
#[test]
fn sweep_freeze_then_a_verdict_lifts_the_marker() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    for verdict in [
        &["verified", "feat-xx", "ok"][..],
        &["feedback-gate", "feat-xx", "testing", "one failure"][..],
    ] {
        let (_handle, url, port) = spawn_broker();
        let tmp = TempDir::new().expect("repo");
        let wts = TempDir::new().expect("worktrees");
        let home = TempDir::new().expect("home");
        let repo = fixture_repo(tmp.path(), port);
        save_session(home.path(), &repo, port, Some(CREDENTIAL));
        let (_wt, gitdir, head) = agent_worktree(&repo, wts.path());
        register(&url, "feat-xx");
        let marker = gitdir.join("paw-frozen");

        let out = sweep(&repo, home.path(), &["freeze", "feat-xx"]);
        assert!(out.status.success(), "{}", combined(&out));
        assert_eq!(
            fs::read_to_string(&marker).expect("marker written").trim(),
            head
        );
        assert!(
            inbox(&url, "feat-xx")
                .iter()
                .any(|m| m["type"] == "orchestrator.freeze" && m["sha"] == head.as_str())
        );

        let out = sweep(&repo, home.path(), verdict);
        assert!(out.status.success(), "{verdict:?}: {}", combined(&out));
        assert!(!marker.exists(), "{verdict:?} must lift the freeze");
    }
}

/// Scenario: A failed freeze publish leaves no marker.
#[test]
fn sweep_freeze_refused_by_the_broker_leaves_no_marker() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, _url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let wts = TempDir::new().expect("worktrees");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some("not-the-credential"));
    let (_wt, gitdir, _head) = agent_worktree(&repo, wts.path());

    let out = sweep(&repo, home.path(), &["freeze", "feat-xx"]);

    assert!(!out.status.success(), "{}", combined(&out));
    assert!(!gitdir.join("paw-frozen").exists());
}

/// `sweep.sh advanced-main` resolves `base`, `new_main_sha` and `merged_at`
/// itself and — Scenario: advanced-main carries the merged tip — sends `merged_sha`,
/// with the authority credential the broker now demands for it.
#[test]
fn sweep_advanced_main_carries_the_merged_tip_with_the_credential() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    // A default branch that is not literally `main` proves `base` is
    // resolved from the checkout rather than hard-coded.
    git(&["branch", "-m", "trunk"]);
    git(&["branch", "feat/auth"]);
    let merged_tip = git(&["rev-parse", "feat/auth"]);
    let new_main = git(&["rev-parse", "--short=12", "HEAD"]);
    register(&url, "feat-yy");

    let out = sweep(
        &repo,
        home.path(),
        &["advanced-main", "feat/auth", "auth landed"],
    );

    assert!(out.status.success(), "{}", combined(&out));
    let msgs: Vec<_> = inbox(&url, "feat-yy")
        .into_iter()
        .filter(|m| m["type"] == "agent.advanced-main")
        .collect();
    assert_eq!(msgs.len(), 1);
    let v = &msgs[0];
    assert_eq!(v["from"], "orchestrator");
    assert_eq!(v["merged_branch"], "feat/auth");
    assert_eq!(v["base"], "trunk");
    assert_eq!(v["new_main_sha"], new_main.as_str());
    assert_eq!(v["summary"], "auth landed");
    assert_eq!(v["merged_sha"], merged_tip.as_str());
}

/// Scenario: advanced-main after finish deleted the branch. `git paw finish`
/// deletes the branch it merged, so the orchestrator passes the tip `finish`
/// reported with `--sha`, and the helper publishes it without resolving the
/// branch.
#[test]
fn sweep_advanced_main_with_sha_publishes_it_for_a_deleted_branch() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));
    register(&url, "feat-yy");

    let out = sweep(
        &repo,
        home.path(),
        &[
            "advanced-main",
            "--sha",
            "ccc333",
            "feat/gone",
            "archived gone",
        ],
    );

    assert!(out.status.success(), "{}", combined(&out));
    let msgs: Vec<_> = inbox(&url, "feat-yy")
        .into_iter()
        .filter(|m| m["type"] == "agent.advanced-main")
        .collect();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["merged_branch"], "feat/gone");
    assert_eq!(msgs[0]["merged_sha"], "ccc333");
}

/// Review round 1: a frozen branch whose HEAD moved after the freeze is not
/// verified; one still at the frozen tip records that tip.
#[test]
fn sweep_verified_on_a_frozen_branch_uses_the_frozen_tip() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let wts = TempDir::new().expect("worktrees");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));
    let (wt, gitdir, head) = agent_worktree(&repo, wts.path());
    register(&url, "feat-xx");
    assert!(
        sweep(&repo, home.path(), &["freeze", "feat-xx"])
            .status
            .success()
    );

    // The worker bypasses the hook and moves its tip.
    let moved = Command::new("git")
        .args([
            "commit",
            "-q",
            "--no-verify",
            "--allow-empty",
            "-m",
            "sneaky",
        ])
        .current_dir(&wt)
        .status()
        .expect("git");
    assert!(moved.success());
    let out = sweep(&repo, home.path(), &["verified", "feat-xx", "ok"]);
    assert_eq!(out.status.code(), Some(1), "{}", combined(&out));
    assert!(combined(&out).contains(&head), "names the frozen tip");
    assert!(
        gitdir.join("paw-frozen").exists(),
        "a refused verify keeps the freeze"
    );
    assert!(
        !inbox(&url, "feat-xx")
            .iter()
            .any(|m| m["type"] == "agent.verified")
    );

    // Back at the frozen tip, the frozen tip is what is verified.
    let reset = Command::new("git")
        .args(["reset", "-q", "--hard", &head])
        .current_dir(&wt)
        .status()
        .expect("git");
    assert!(reset.success());
    let out = sweep(&repo, home.path(), &["verified", "feat-xx", "ok"]);
    assert!(out.status.success(), "{}", combined(&out));
    assert!(
        inbox(&url, "feat-xx")
            .iter()
            .any(|m| m["type"] == "agent.verified" && m["payload"]["sha"] == head.as_str())
    );
    assert!(!gitdir.join("paw-frozen").exists());
}

/// `sweep.sh unfreeze` removes a stale marker; `freeze` refuses the main
/// checkout.
#[test]
fn sweep_unfreeze_removes_a_stale_marker_and_freeze_refuses_the_main_checkout() {
    if !shell_tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (_handle, _url, port) = spawn_broker();
    let tmp = TempDir::new().expect("repo");
    let wts = TempDir::new().expect("worktrees");
    let home = TempDir::new().expect("home");
    let repo = fixture_repo(tmp.path(), port);
    save_session(home.path(), &repo, port, Some(CREDENTIAL));
    let (_wt, gitdir, _head) = agent_worktree(&repo, wts.path());
    fs::write(gitdir.join("paw-frozen"), "abc123\n").unwrap();

    let out = sweep(&repo, home.path(), &["unfreeze", "feat-xx"]);
    assert!(out.status.success(), "{}", combined(&out));
    assert!(!gitdir.join("paw-frozen").exists());

    // The main checkout is on `main`, which derives agent id `agent-main`.
    let out = sweep(&repo, home.path(), &["freeze", "agent-main"]);
    assert_eq!(out.status.code(), Some(2), "{}", combined(&out));
    assert!(!repo.join(".git/paw-frozen").exists());
}
