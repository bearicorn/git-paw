//! End-to-end integration tests for `session-receipt-hygiene` (Bug 2).
//!
//! Exercises the production binary against a controlled receipt directory
//! (via a `HOME` override) so the cross-module flow — receipt on disk →
//! `tmux has-session` liveness probe → `cmd_status` / `cmd_purge --stale`
//! display & purge decision — is covered behaviourally, not just at the unit
//! level (`DisplayStatus::from_receipt`).
//!
//! The `status` and `purge` tests deliberately do NOT call `setup_test_repo()`
//! (the live-session guard helper): every session name they use is
//! guaranteed-absent from tmux, so the probe returns non-zero without ever
//! creating or touching a real tmux session. The `start` recovery tests launch
//! a real session on a test-owned tmux socket and kill that socket's server.

mod helpers;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Output};
use std::time::{Duration, SystemTime};

use assert_cmd::Command;
use git_paw::session::{Session, SessionMode, SessionStatus, WorktreeEntry};
use helpers::TmuxTestEnv;
use serial_test::serial;
use tempfile::TempDir;

fn cmd() -> Command {
    Command::cargo_bin("git-paw").expect("binary exists")
}

/// The sessions directory the binary resolves for a given fake `HOME`,
/// mirroring `git_paw::dirs::data_dir()`.
fn sessions_dir_for_home(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    }
}

/// Canonicalises a path so it matches what `git rev-parse --show-toplevel`
/// (via `git::validate_repo`) returns — on macOS `/var/...` resolves to
/// `/private/var/...`, and a receipt keyed on the un-canonicalised path would
/// never match the running `status` invocation's repo root.
fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// Initialises a minimal committed git repo (used as the receipt's
/// `repo_path`, so purge's git probes operate against a real repository).
fn init_git_repo(dir: &Path) {
    let run = |args: &[&str]| {
        StdCommand::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("git command");
    };
    run(&["init", "-q"]);
    run(&["config", "user.email", "t@e.st"]);
    run(&["config", "user.name", "Test"]);
    fs::write(dir.join("README.md"), "x").expect("write readme");
    run(&["add", "."]);
    run(&["commit", "-q", "-m", "init"]);
}

fn receipt(session_name: &str, repo_path: &Path, status: SessionStatus) -> Session {
    Session {
        session_name: git_paw::domain::SessionName::from_recorded(session_name.to_string()),
        repo_path: repo_path.to_path_buf(),
        project_name: "stale-hygiene".to_string(),
        created_at: SystemTime::now(),
        status,
        worktrees: vec![],
        broker_port: None,
        broker_bind: None,
        broker_log_path: None,
        mode: SessionMode::Bare,
        dashboard_pane: None,
        layout: None,
        broker_authority: None,
        grid: None,
        orchestrator_invocations: Vec::new(),
        ..git_paw::session::test_support::session()
    }
}

/// A unique-ish session name that is guaranteed absent from tmux. Avoids
/// `Math.random`-style flakiness by deriving from the test's repo path.
fn dead_name(tag: &str) -> String {
    format!("paw-stale-hygiene-{tag}-doesnotexist")
}

/// Creates a worktree for a new branch `branch` under `repo/.wt/` (excluded
/// from the main checkout, and removed with the repo's `TempDir`) and returns
/// its path.
fn add_worktree(repo: &Path, branch: &str) -> PathBuf {
    fs::write(repo.join(".git/info/exclude"), ".wt/\n").expect("exclude .wt");
    let path = repo.join(".wt").join(branch.replace('/', "-"));
    let out = StdCommand::new("git")
        .current_dir(repo)
        .args(["worktree", "add", "-q", "-b", branch])
        .arg(&path)
        .output()
        .expect("git worktree add");
    assert!(
        out.status.success(),
        "git worktree add failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    canon(&path)
}

fn worktree_entry(branch: &str, path: &Path) -> WorktreeEntry {
    WorktreeEntry {
        branch: branch.to_string(),
        worktree_path: git_paw::domain::WorktreePath::new(path.to_path_buf()),
        cli: "cat".to_string(),
        profile: None,
        branch_created: true,
        base_branch: None,
        pending_boot_prompt: None,
        pending_entry_point: None,
        runtime_slot: None,
        cli_session_id: None,
        conversation_started: None,
        spec_id: None,
        ..git_paw::session::test_support::worktree_entry()
    }
}

fn branch_exists(repo: &Path, branch: &str) -> bool {
    StdCommand::new("git")
        .current_dir(repo)
        .args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/heads/{branch}"))
        .output()
        .expect("git rev-parse")
        .status
        .success()
}

fn tmux_available() -> bool {
    StdCommand::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

// ---------------------------------------------------------------------------
// status — stale display
// ---------------------------------------------------------------------------

/// Spec scenario "An absent tmux session still reports stale with tmux not
/// running" — the counterpart to `agent_pane_liveness_e2e.rs`, where the tmux
/// session exists but its agent panes exited.
#[test]
fn status_reports_stale_for_active_receipt_with_dead_tmux() {
    let home = TempDir::new().expect("home");
    let repo = TempDir::new().expect("repo");
    init_git_repo(repo.path());

    let sdir = sessions_dir_for_home(home.path());
    fs::create_dir_all(&sdir).expect("create sessions dir");
    let name = dead_name("status");
    git_paw::session::save_session_in(
        &receipt(&name, &canon(repo.path()), SessionStatus::Active),
        &sdir,
    )
    .expect("save receipt");

    // JSON output carries the additive "stale" status value.
    let json = cmd()
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["status", "--json"])
        .output()
        .expect("status --json");
    assert!(json.status.success(), "status --json should succeed");
    let stdout = String::from_utf8_lossy(&json.stdout);
    assert!(
        stdout.contains("\"status\":\"stale\"") || stdout.contains("\"status\": \"stale\""),
        "JSON status should be stale; got:\n{stdout}"
    );
    assert!(
        stdout.contains("\"terminal_alive\":false") || stdout.contains("\"terminal_alive\": false"),
        "an absent tmux session is not running; got:\n{stdout}"
    );

    // Human output shows the red icon + the recovery hint.
    let human = cmd()
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .arg("status")
        .output()
        .expect("status");
    let h = String::from_utf8_lossy(&human.stdout);
    assert!(
        h.contains("stale"),
        "human status should mention stale;\n{h}"
    );
    assert!(
        h.contains('\u{1f534}'),
        "human status should show the red stale icon;\n{h}"
    );
}

// ---------------------------------------------------------------------------
// start — a stale session is recovered on its worktrees
// ---------------------------------------------------------------------------

/// Supervisor-mode config with `cat` as the stand-in CLI: it stays alive and
/// reads the boot block like a real CLI instead of executing it.
fn write_supervisor_config(repo: &Path) {
    let paw_dir = repo.join(".git-paw");
    fs::create_dir_all(&paw_dir).expect("create .git-paw");
    fs::write(
        paw_dir.join("config.toml"),
        "default_cli = \"cat\"\n\n[clis.cat]\ncommand = \"cat\"\n\n\
         [supervisor]\nenabled = true\ncli = \"cat\"\n",
    )
    .expect("write config");
}

fn paw(repo: &Path, home: &Path, tmux_env: &TmuxTestEnv, args: &[&str]) -> Output {
    let mut c = cmd();
    tmux_env.apply_assert(&mut c);
    c.current_dir(repo)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(args)
        .timeout(Duration::from_secs(60))
        .output()
        .expect("run git-paw")
}

fn text(out: &Output) -> String {
    format!(
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn tmux(tmux_env: &TmuxTestEnv, args: &[&str]) -> Output {
    let mut c = StdCommand::new("tmux");
    tmux_env.apply(&mut c);
    c.args(args).output().expect("run tmux")
}

/// The receipt as JSON.
fn read_receipt(home: &Path, session: &str) -> serde_json::Value {
    let path = sessions_dir_for_home(home).join(format!("{session}.json"));
    serde_json::from_str(&fs::read_to_string(&path).expect("read receipt")).expect("parse receipt")
}

/// The recorded worktree path of `branch`.
fn recorded_worktree(home: &Path, session: &str, branch: &str) -> PathBuf {
    read_receipt(home, session)["worktrees"]
        .as_array()
        .expect("worktrees array")
        .iter()
        .find(|w| w["branch"] == branch)
        .and_then(|w| w["worktree_path"].as_str())
        .map_or_else(|| panic!("{branch} recorded in the receipt"), PathBuf::from)
}

fn agent_pane_count(tmux_env: &TmuxTestEnv, session: &str) -> usize {
    let out = tmux(
        tmux_env,
        &[
            "list-panes",
            "-t",
            &format!("{session}:0"),
            "-F",
            "#{pane_index}",
        ],
    );
    // The broker is off, so there is no dashboard pane: every pane is an agent.
    String::from_utf8_lossy(&out.stdout).lines().count()
}

/// Launches a supervisor session for `branches`, then kills the test socket's
/// tmux server so its receipt is left `active` with no tmux session: stale.
/// Returns the session name.
fn stale_session(repo: &Path, home: &Path, tmux_env: &TmuxTestEnv, branches: &str) -> String {
    let out = paw(
        repo,
        home,
        tmux_env,
        &["start", "--supervisor", "--branches", branches],
    );
    assert!(out.status.success(), "start failed; {}", text(&out));
    let session = String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|l| l.contains("tmux attach -t"))
        .and_then(|l| l.split_whitespace().last())
        .expect("session name in start stdout")
        .to_string();
    tmux(tmux_env, &["kill-server"]);
    let status = paw(repo, home, tmux_env, &["status"]);
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("stale"),
        "the session must be stale before the test acts; {}",
        text(&status)
    );
    session
}

/// Scenario "A stale session is recovered on its existing worktrees".
#[test]
#[serial]
fn start_recovers_a_stale_session_on_its_worktrees() {
    let tr = helpers::setup_test_repo();
    write_supervisor_config(tr.path());
    let home = TempDir::new().expect("home");
    let tmux_env = helpers::tmux_test_env();
    let session = stale_session_with_dirty_a(tr.path(), home.path(), &tmux_env, "feat/a,feat/b");
    let wt_a = recorded_worktree(home.path(), &session, "feat/a");
    let dirty_before = fs::read(wt_a.join("wip.txt")).expect("dirty file");

    let out = paw(
        tr.path(),
        home.path(),
        &tmux_env,
        &["start", "--supervisor"],
    );
    let agents = agent_pane_count(&tmux_env, &session);
    let receipt = read_receipt(home.path(), &session);
    tmux(&tmux_env, &["kill-server"]);

    assert!(out.status.success(), "start failed; {}", text(&out));
    assert_eq!(
        agents,
        2,
        "one agent surface per recorded worktree; {}",
        text(&out)
    );
    assert_eq!(
        fs::read(wt_a.join("wip.txt")).expect("dirty file survives"),
        dirty_before,
        "uncommitted work must be byte-identical"
    );
    assert!(branch_exists(tr.path(), "feat/a"), "feat/a kept");
    assert!(branch_exists(tr.path(), "feat/b"), "no-commit feat/b kept");
    assert_eq!(receipt["status"], "active", "receipt: {receipt}");
}

/// [`stale_session`], with an uncommitted file written into `feat/a`'s
/// worktree before the tmux server dies.
fn stale_session_with_dirty_a(
    repo: &Path,
    home: &Path,
    tmux_env: &TmuxTestEnv,
    branches: &str,
) -> String {
    let out = paw(
        repo,
        home,
        tmux_env,
        &["start", "--supervisor", "--branches", branches],
    );
    assert!(out.status.success(), "start failed; {}", text(&out));
    let session = String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|l| l.contains("tmux attach -t"))
        .and_then(|l| l.split_whitespace().last())
        .expect("session name in start stdout")
        .to_string();
    let wt_a = recorded_worktree(home, &session, "feat/a");
    fs::write(wt_a.join("wip.txt"), b"uncommitted work\n").expect("write wip");
    tmux(tmux_env, &["kill-server"]);
    session
}

/// Scenario "The recovery notice names the session".
#[test]
#[serial]
fn start_on_a_stale_session_prints_the_recovery_notice() {
    let tr = helpers::setup_test_repo();
    write_supervisor_config(tr.path());
    let home = TempDir::new().expect("home");
    let tmux_env = helpers::tmux_test_env();
    let session = stale_session(tr.path(), home.path(), &tmux_env, "feat/a");

    let out = paw(
        tr.path(),
        home.path(),
        &tmux_env,
        &["start", "--supervisor"],
    );
    tmux(&tmux_env, &["kill-server"]);

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "start failed; {}", text(&out));
    for needle in [
        format!("session '{session}'"),
        "last seen".to_string(),
        "tmux session no longer exists".to_string(),
        "recovering it on its existing worktrees".to_string(),
    ] {
        assert!(
            stderr.contains(&needle),
            "missing {needle:?}; {}",
            text(&out)
        );
    }
    assert!(
        !stderr.contains("removed stale session receipt"),
        "the old purge notice must be gone; {}",
        text(&out)
    );
}

/// Scenario "A launch selection is not applied to a recovered stale session".
#[test]
#[serial]
fn stale_recovery_ignores_the_launch_selection() {
    let tr = helpers::setup_test_repo();
    write_supervisor_config(tr.path());
    let home = TempDir::new().expect("home");
    let tmux_env = helpers::tmux_test_env();
    let session = stale_session(tr.path(), home.path(), &tmux_env, "feat/a");

    let out = paw(
        tr.path(),
        home.path(),
        &tmux_env,
        &["start", "--supervisor", "--branches", "feat/c"],
    );
    let agents = agent_pane_count(&tmux_env, &session);
    let receipt = read_receipt(home.path(), &session);
    tmux(&tmux_env, &["kill-server"]);

    assert!(out.status.success(), "start failed; {}", text(&out));
    assert_eq!(agents, 1, "recovered with feat/a only; {}", text(&out));
    let branches: Vec<&str> = receipt["worktrees"]
        .as_array()
        .expect("worktrees")
        .iter()
        .filter_map(|w| w["branch"].as_str())
        .collect();
    assert_eq!(branches, ["feat/a"]);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("the launch selection was not applied"),
        "{}",
        text(&out)
    );
    assert!(!branch_exists(tr.path(), "feat/c"), "no branch for feat/c");
    let worktrees = StdCommand::new("git")
        .current_dir(tr.path())
        .args(["worktree", "list"])
        .output()
        .expect("git worktree list");
    assert!(
        !String::from_utf8_lossy(&worktrees.stdout).contains("feat-c"),
        "no worktree for feat/c"
    );
}

// ---------------------------------------------------------------------------
// purge --stale
// ---------------------------------------------------------------------------

#[test]
fn purge_stale_removes_stale_receipt_only() {
    let home = TempDir::new().expect("home");
    let repo = TempDir::new().expect("repo");
    init_git_repo(repo.path());

    let sdir = sessions_dir_for_home(home.path());
    fs::create_dir_all(&sdir).expect("create sessions dir");

    // One stale receipt (active + dead tmux) and one stopped receipt (never
    // stale — must survive). Different repo_path per receipt so neither is
    // skipped as a duplicate.
    let stale_name = dead_name("purge-stale");
    let stopped_name = dead_name("purge-stopped");
    git_paw::session::save_session_in(
        &receipt(&stale_name, repo.path(), SessionStatus::Active),
        &sdir,
    )
    .expect("save stale");
    git_paw::session::save_session_in(
        &receipt(&stopped_name, repo.path(), SessionStatus::Stopped),
        &sdir,
    )
    .expect("save stopped");

    let out = cmd()
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--stale"])
        .output()
        .expect("purge --stale");
    assert!(out.status.success(), "purge --stale should exit 0");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Purged stale session"),
        "should announce the purged stale session;\n{stdout}"
    );

    // The stale receipt file is gone; the stopped one remains untouched.
    assert!(
        !sdir.join(format!("{stale_name}.json")).exists(),
        "stale receipt should be purged"
    );
    assert!(
        sdir.join(format!("{stopped_name}.json")).exists(),
        "stopped (non-stale) receipt must be left intact"
    );
}

#[test]
fn purge_stale_with_nothing_stale_exits_zero() {
    let home = TempDir::new().expect("home");
    let repo = TempDir::new().expect("repo");
    init_git_repo(repo.path());

    let sdir = sessions_dir_for_home(home.path());
    fs::create_dir_all(&sdir).expect("create sessions dir");
    // Only a stopped receipt — nothing stale to purge.
    let stopped_name = dead_name("nothing");
    git_paw::session::save_session_in(
        &receipt(&stopped_name, repo.path(), SessionStatus::Stopped),
        &sdir,
    )
    .expect("save stopped");

    let out = cmd()
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--stale"])
        .output()
        .expect("purge --stale");
    assert!(
        out.status.success(),
        "purge --stale should exit 0 with nothing stale"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("No stale sessions to purge"),
        "should report nothing to purge;\n{stdout}"
    );
    assert!(
        sdir.join(format!("{stopped_name}.json")).exists(),
        "stopped receipt must survive a --stale purge"
    );
}

/// Scenario "--stale + --force is well-defined": a stale session with
/// uncommitted work is purged, a non-stale one is not.
#[test]
fn purge_stale_with_force_is_well_defined() {
    let home = TempDir::new().expect("home");
    let repo = TempDir::new().expect("repo");
    init_git_repo(repo.path());
    let wt = add_worktree(repo.path(), "feat/a");
    fs::write(wt.join("wip.txt"), "uncommitted").expect("write wip");

    let sdir = sessions_dir_for_home(home.path());
    fs::create_dir_all(&sdir).expect("create sessions dir");
    let stale_name = dead_name("sf-stale");
    let stopped_name = dead_name("sf-stopped");
    let mut stale = receipt(&stale_name, repo.path(), SessionStatus::Active);
    stale.worktrees.push(worktree_entry("feat/a", &wt));
    git_paw::session::save_session_in(&stale, &sdir).expect("save stale");
    git_paw::session::save_session_in(
        &receipt(&stopped_name, repo.path(), SessionStatus::Stopped),
        &sdir,
    )
    .expect("save stopped");

    let out = cmd()
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--stale", "--force"])
        .output()
        .expect("purge --stale --force");
    assert!(out.status.success(), "purge --stale --force should exit 0");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(&format!("Purged stale session '{stale_name}'")),
        "--force purges the dirty stale session;\n{stdout}"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("uncommitted changes that will be lost")
            && stderr.contains("feat/a")
            && stderr.contains("(1 files)"),
        "the dirty worktree is listed before it goes;\nstderr:\n{stderr}"
    );
    assert!(
        !wt.exists(),
        "its worktree is removed, uncommitted work included"
    );
    assert!(
        !sdir.join(format!("{stale_name}.json")).exists(),
        "stale receipt should be purged under --stale --force"
    );
    assert!(
        sdir.join(format!("{stopped_name}.json")).exists(),
        "--force must NOT widen --stale to purge the non-stale (stopped) receipt"
    );
}

/// Scenario "--stale skips a stale session with uncommitted work".
#[test]
fn purge_stale_skips_a_session_with_uncommitted_work() {
    let home = TempDir::new().expect("home");
    let repo = TempDir::new().expect("repo");
    init_git_repo(repo.path());
    let wt = add_worktree(repo.path(), "feat/a");
    fs::write(wt.join("wip.txt"), "uncommitted").expect("write wip");

    let sdir = sessions_dir_for_home(home.path());
    fs::create_dir_all(&sdir).expect("create sessions dir");
    let name = dead_name("skip-dirty");
    let mut stale = receipt(&name, repo.path(), SessionStatus::Active);
    stale.worktrees.push(worktree_entry("feat/a", &wt));
    git_paw::session::save_session_in(&stale, &sdir).expect("save stale");
    let receipt_before = fs::read(sdir.join(format!("{name}.json"))).expect("receipt");

    let out = cmd()
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--stale"])
        .output()
        .expect("purge --stale");

    assert!(out.status.success(), "a skipped session is not an error");
    let stdout = String::from_utf8_lossy(&out.stdout);
    for needle in [
        name.as_str(),
        "feat/a",
        "(1 files)",
        "git paw start",
        "git paw purge --stale --force",
    ] {
        assert!(stdout.contains(needle), "missing {needle:?};\n{stdout}");
    }
    assert_eq!(
        fs::read_to_string(wt.join("wip.txt")).expect("wip kept"),
        "uncommitted"
    );
    assert!(branch_exists(repo.path(), "feat/a"), "branch kept");
    assert_eq!(
        fs::read(sdir.join(format!("{name}.json"))).expect("receipt kept"),
        receipt_before,
        "receipt unchanged"
    );
}

/// Scenario "The preview names a dirty worktree before the prompt", answered
/// no through a real TTY.
#[test]
#[serial]
fn purge_preview_lists_dirty_worktrees() {
    if !helpers::pty::tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let tmux_env = helpers::tmux_test_env();
    let _proc = tmux_env.apply_to_process();

    let home = TempDir::new().expect("home");
    let repo = TempDir::new().expect("repo");
    init_git_repo(repo.path());
    let wt = add_worktree(repo.path(), "feat/a");
    for n in 1..=3 {
        fs::write(wt.join(format!("f{n}.txt")), "base").expect("write");
    }
    let git = |args: &[&str]| {
        let ok = StdCommand::new("git")
            .current_dir(&wt)
            .args(args)
            .status()
            .expect("git")
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "three files"]);
    for n in 1..=3 {
        fs::write(wt.join(format!("f{n}.txt")), "modified").expect("modify");
    }

    let sdir = sessions_dir_for_home(home.path());
    fs::create_dir_all(&sdir).expect("create sessions dir");
    let name = dead_name("preview");
    let mut session = receipt(&name, &canon(repo.path()), SessionStatus::Stopped);
    session.worktrees.push(worktree_entry("feat/a", &wt));
    git_paw::session::save_session_in(&session, &sdir).expect("save receipt");

    let pane = helpers::pty::unique_session_name("paw-purge-preview");
    helpers::pty::create_detached_session(&pane, home.path());
    let bin = env!("CARGO_BIN_EXE_git-paw");
    let line = format!(
        "cd '{}' && '{bin}' purge; echo PURGE-EXIT",
        repo.path().display()
    );
    helpers::pty::send_keys(&pane, &[&line, "Enter"]);
    helpers::pty::wait_for_pane(&pane, "Continue?", Duration::from_secs(20));
    let before_prompt = helpers::pty::capture(&pane);
    helpers::pty::send_keys(&pane, &["n"]);
    helpers::pty::wait_for_pane(&pane, "PURGE-EXIT", Duration::from_secs(20));
    helpers::pty::kill_session(&pane);

    let warning = before_prompt
        .find("uncommitted changes that will be lost")
        .expect("dirty warning shown");
    let prompt = before_prompt.find("Continue?").expect("prompt shown");
    assert!(
        warning < prompt,
        "the warning precedes the prompt:\n{before_prompt}"
    );
    assert!(
        before_prompt.contains("feat/a") && before_prompt.contains("(3 files)"),
        "branch and count named:\n{before_prompt}"
    );
    let flat: String = before_prompt.split_whitespace().collect();
    let path: String = wt.display().to_string().split_whitespace().collect();
    assert!(flat.contains(&path), "path named:\n{before_prompt}");
    assert_eq!(
        fs::read_to_string(wt.join("f1.txt")).expect("files kept"),
        "modified"
    );
    assert!(sdir.join(format!("{name}.json")).exists(), "session kept");
}

// ---------------------------------------------------------------------------
// purge --stale — repository scope (purge-stale-repo-scope)
// ---------------------------------------------------------------------------

#[test]
fn purge_stale_default_scope_leaves_other_repo_stale_session_intact() {
    let home = TempDir::new().expect("home");
    let repo_a = TempDir::new().expect("repo a");
    let repo_b = TempDir::new().expect("repo b");
    init_git_repo(repo_a.path());
    init_git_repo(repo_b.path());

    let sdir = sessions_dir_for_home(home.path());
    fs::create_dir_all(&sdir).expect("create sessions dir");

    let stale_a = dead_name("scope-a");
    let stale_b = dead_name("scope-b");
    git_paw::session::save_session_in(
        &receipt(&stale_a, repo_a.path(), SessionStatus::Active),
        &sdir,
    )
    .expect("save repo a stale receipt");
    git_paw::session::save_session_in(
        &receipt(&stale_b, repo_b.path(), SessionStatus::Active),
        &sdir,
    )
    .expect("save repo b stale receipt");

    let out = cmd()
        .current_dir(repo_a.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--stale"])
        .output()
        .expect("purge --stale");
    assert!(out.status.success(), "purge --stale should exit 0");

    assert!(
        !sdir.join(format!("{stale_a}.json")).exists(),
        "the current repository's stale receipt should be purged"
    );
    assert!(
        sdir.join(format!("{stale_b}.json")).exists(),
        "a different repository's stale receipt must NOT be touched by the default scope"
    );
}

#[test]
fn purge_stale_all_repos_sweeps_every_repository() {
    let home = TempDir::new().expect("home");
    let repo_a = TempDir::new().expect("repo a");
    let repo_b = TempDir::new().expect("repo b");
    init_git_repo(repo_a.path());
    init_git_repo(repo_b.path());

    let sdir = sessions_dir_for_home(home.path());
    fs::create_dir_all(&sdir).expect("create sessions dir");

    let stale_a = dead_name("allrepos-a");
    let stale_b = dead_name("allrepos-b");
    git_paw::session::save_session_in(
        &receipt(&stale_a, repo_a.path(), SessionStatus::Active),
        &sdir,
    )
    .expect("save repo a stale receipt");
    git_paw::session::save_session_in(
        &receipt(&stale_b, repo_b.path(), SessionStatus::Active),
        &sdir,
    )
    .expect("save repo b stale receipt");

    let out = cmd()
        .current_dir(repo_a.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--stale", "--all-repos"])
        .output()
        .expect("purge --stale --all-repos");
    assert!(
        out.status.success(),
        "purge --stale --all-repos should exit 0"
    );

    assert!(
        !sdir.join(format!("{stale_a}.json")).exists(),
        "the current repository's stale receipt should be purged under --all-repos"
    );
    assert!(
        !sdir.join(format!("{stale_b}.json")).exists(),
        "another repository's stale receipt should also be purged under --all-repos"
    );
}

#[test]
fn purge_all_repos_without_stale_is_rejected_by_the_binary() {
    let home = TempDir::new().expect("home");
    let repo = TempDir::new().expect("repo");
    init_git_repo(repo.path());

    let out = cmd()
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--all-repos"])
        .output()
        .expect("purge --all-repos");
    assert!(
        !out.status.success(),
        "--all-repos without --stale should be rejected"
    );
}

// ---------------------------------------------------------------------------
// purge --stale — fail-safe live guarantee (purge-stale-repo-scope)
// ---------------------------------------------------------------------------

#[test]
fn purge_stale_never_purges_a_live_session_in_the_current_repository() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let tmux_env = helpers::tmux_test_env();

    let session_name = "paw-stale-hygiene-live-current-e2e-test";
    let mut new_session = StdCommand::new("tmux");
    new_session.args(["new-session", "-d", "-s", session_name]);
    let created = tmux_env
        .apply(&mut new_session)
        .status()
        .expect("tmux new-session");
    assert!(created.success(), "failed to create the test tmux session");

    let home = TempDir::new().expect("home");
    let repo = TempDir::new().expect("repo");
    init_git_repo(repo.path());

    let sdir = sessions_dir_for_home(home.path());
    fs::create_dir_all(&sdir).expect("create sessions dir");
    git_paw::session::save_session_in(
        &receipt(session_name, repo.path(), SessionStatus::Active),
        &sdir,
    )
    .expect("save live receipt");

    let mut purge = cmd();
    tmux_env.apply_assert(&mut purge);
    let out = purge
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--stale"])
        .output()
        .expect("purge --stale");

    let mut kill = StdCommand::new("tmux");
    kill.args(["kill-session", "-t", session_name]);
    let _ = tmux_env.apply(&mut kill).output();

    assert!(out.status.success(), "purge --stale should exit 0");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("No stale sessions to purge"),
        "a live session in scope is not stale, so nothing should be purged;\n{stdout}"
    );
    assert!(
        sdir.join(format!("{session_name}.json")).exists(),
        "a live session's receipt must never be purged by --stale"
    );
}

#[test]
fn purge_stale_all_repos_never_purges_a_live_session_in_another_repository() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let tmux_env = helpers::tmux_test_env();

    let session_name = "paw-stale-hygiene-live-other-e2e-test";
    let mut new_session = StdCommand::new("tmux");
    new_session.args(["new-session", "-d", "-s", session_name]);
    let created = tmux_env
        .apply(&mut new_session)
        .status()
        .expect("tmux new-session");
    assert!(created.success(), "failed to create the test tmux session");

    let home = TempDir::new().expect("home");
    let repo_a = TempDir::new().expect("repo a (stale)");
    let repo_b = TempDir::new().expect("repo b (live)");
    init_git_repo(repo_a.path());
    init_git_repo(repo_b.path());

    let sdir = sessions_dir_for_home(home.path());
    fs::create_dir_all(&sdir).expect("create sessions dir");

    let stale_name = dead_name("allrepos-live-guard");
    git_paw::session::save_session_in(
        &receipt(&stale_name, repo_a.path(), SessionStatus::Active),
        &sdir,
    )
    .expect("save repo a stale receipt");
    git_paw::session::save_session_in(
        &receipt(session_name, repo_b.path(), SessionStatus::Active),
        &sdir,
    )
    .expect("save repo b live receipt");

    let mut purge = cmd();
    tmux_env.apply_assert(&mut purge);
    let out = purge
        .current_dir(repo_a.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--stale", "--all-repos"])
        .output()
        .expect("purge --stale --all-repos");

    let mut has_session = StdCommand::new("tmux");
    has_session.args(["has-session", "-t", session_name]);
    let still_alive = tmux_env
        .apply(&mut has_session)
        .status()
        .expect("tmux has-session")
        .success();

    let mut kill = StdCommand::new("tmux");
    kill.args(["kill-session", "-t", session_name]);
    let _ = tmux_env.apply(&mut kill).output();

    assert!(
        out.status.success(),
        "purge --stale --all-repos should exit 0"
    );
    assert!(
        !sdir.join(format!("{stale_name}.json")).exists(),
        "the other repository's stale receipt should still be purged"
    );
    assert!(
        sdir.join(format!("{session_name}.json")).exists(),
        "a live session's receipt must never be purged, even under --all-repos"
    );
    assert!(
        still_alive,
        "a live session's tmux session must never be killed by --stale --all-repos"
    );
}
