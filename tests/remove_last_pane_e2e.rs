//! `git paw remove` refuses to close a live session's last pane, and still
//! removes the last agent of a session a dashboard pane keeps open
//! (`git-add-remove-branch`: "Remove refuses to close a session's last pane").
//!
//! Real tmux on a per-test socket and an isolated `HOME`; skips without tmux.

use std::fs;
use std::path::Path;
use std::process::{Command as StdCommand, Output};

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

mod helpers;
use helpers::*;

fn tmux_available() -> bool {
    StdCommand::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A bare config whose agents run `cat`, with the broker on or off.
fn write_config(repo: &Path, broker: bool) {
    let paw_dir = repo.join(".git-paw");
    fs::create_dir_all(&paw_dir).expect("create .git-paw");
    let broker = if broker {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("ephemeral port")
            .port();
        // An unversioned config with the broker on implies a dashboard; the
        // tests ask for one with `--dashboard` instead.
        format!("[broker]\nenabled = true\nport = {port}\n\n[dashboard]\nenabled = false\n")
    } else {
        "[broker]\nenabled = false\n".to_string()
    };
    fs::write(
        paw_dir.join("config.toml"),
        format!("default_cli = \"cat\"\n\n[clis.cat]\ncommand = \"cat\"\n\n{broker}"),
    )
    .expect("write config");
}

fn paw(repo: &Path, home: &Path, tmux_env: &TmuxTestEnv, args: &[&str]) -> Output {
    let mut c = Command::cargo_bin("git-paw").expect("binary exists");
    tmux_env.apply_assert(&mut c);
    c.current_dir(repo)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(args)
        .timeout(LAUNCH_TIMEOUT)
        .output()
        .expect("run git paw")
}

/// Starts a bare one-agent session on branch `a` and returns its name.
fn start_one_agent(repo: &Path, home: &Path, tmux_env: &TmuxTestEnv, extra: &[&str]) -> String {
    let mut args = vec!["start", "--cli", "cat", "--branches", "a"];
    args.extend(extra);
    let out = paw(repo, home, tmux_env, &args);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "start failed ({}); stdout:\n{stdout}\nstderr:\n{}",
        describe_exit(out.status),
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
        .lines()
        .find(|l| l.contains("tmux attach -t"))
        .and_then(|l| l.split_whitespace().last())
        .expect("session name in start stdout")
        .to_string()
}

fn tmux(tmux_env: &TmuxTestEnv, args: &[&str]) -> Output {
    let mut c = StdCommand::new("tmux");
    tmux_env.apply(&mut c);
    c.args(args).output().expect("run tmux")
}

fn session_alive(tmux_env: &TmuxTestEnv, session: &str) -> bool {
    tmux(tmux_env, &["has-session", "-t", session])
        .status
        .success()
}

fn pane_count(tmux_env: &TmuxTestEnv, session: &str) -> usize {
    String::from_utf8_lossy(&tmux(tmux_env, &["list-panes", "-t", session]).stdout)
        .lines()
        .count()
}

fn receipt(home: &Path, session: &str) -> String {
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    };
    fs::read_to_string(dir.join(format!("{session}.json"))).expect("read session receipt")
}

/// Scenario "The last agent of a session without a dashboard is kept", in
/// both output modes, with and without the broker: the broker's own window
/// does not keep the agent grid open.
#[test]
#[serial]
fn removing_the_last_pane_is_refused_and_changes_nothing() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    for (json, broker) in [(false, false), (true, false), (false, true)] {
        let tr = setup_test_repo();
        write_config(tr.path(), broker);
        let home = TempDir::new().unwrap();
        let tmux_env = tmux_test_env();
        let session = start_one_agent(tr.path(), home.path(), &tmux_env, &[]);
        let worktree = tr.path().parent().unwrap().join("repo-a");
        let receipt_before = receipt(home.path(), &session);

        let args: &[&str] = if json {
            &["remove", "--json", "a"]
        } else {
            &["remove", "a"]
        };
        let out = paw(tr.path(), home.path(), &tmux_env, args);
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        let alive = session_alive(&tmux_env, &session);
        let panes = pane_count(&tmux_env, &session);
        let _ = tmux(&tmux_env, &["kill-session", "-t", &session]);

        assert!(
            !out.status.success(),
            "remove must be refused (json={json}, broker={broker}):\n{stderr}"
        );
        assert!(
            stderr.lines().any(|l| l.starts_with("error:"))
                && stderr.contains("git paw stop")
                && stderr.contains("git paw purge"),
            "the refusal must name stop and purge (json={json}, broker={broker}):\n{stderr}"
        );
        assert!(
            out.stdout.is_empty(),
            "a refusal prints no result document (json={json}, broker={broker})"
        );
        assert!(
            alive,
            "the session must stay live (json={json}, broker={broker})"
        );
        assert_eq!(
            panes, 1,
            "the agent's pane must stay (json={json}, broker={broker})"
        );
        assert!(
            worktree.exists(),
            "the worktree must stay (json={json}, broker={broker})"
        );
        assert_eq!(
            receipt(home.path(), &session),
            receipt_before,
            "the receipt must be unchanged (json={json}, broker={broker})"
        );
    }
}

/// Scenario "The last agent of a session with a dashboard can be removed".
#[test]
#[serial]
fn the_last_agent_of_a_session_with_a_dashboard_is_removed() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), true);
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();
    let session = start_one_agent(tr.path(), home.path(), &tmux_env, &["--dashboard"]);
    assert_eq!(
        pane_count(&tmux_env, &session),
        2,
        "a dashboard pane and the agent's"
    );

    let out = paw(tr.path(), home.path(), &tmux_env, &["remove", "a"]);
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let alive = session_alive(&tmux_env, &session);
    let panes = pane_count(&tmux_env, &session);
    let _ = tmux(&tmux_env, &["kill-session", "-t", &session]);

    assert!(out.status.success(), "remove must proceed:\n{stderr}");
    assert!(alive, "the session must stay live");
    assert_eq!(panes, 1, "only the dashboard pane is left");
    let saved: serde_json::Value =
        serde_json::from_str(&receipt(home.path(), &session)).expect("parse receipt");
    assert_eq!(
        saved["worktrees"].as_array().map(Vec::len),
        Some(0),
        "the agent must leave the receipt: {saved}"
    );
}

/// A live session whose grid window is gone (only its broker window left, as
/// an earlier git-paw's `remove` could leave it) refuses `add` with an
/// `error:` line instead of crashing.
#[test]
#[serial]
fn add_refuses_a_session_without_its_agent_grid() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), true);
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();
    let session = start_one_agent(tr.path(), home.path(), &tmux_env, &[]);
    assert!(
        tmux(&tmux_env, &["kill-window", "-t", &format!("{session}:0")])
            .status
            .success(),
        "close the grid window"
    );
    assert!(
        session_alive(&tmux_env, &session),
        "the broker window stays"
    );

    let out = paw(
        tr.path(),
        home.path(),
        &tmux_env,
        &["add", "b", "--cli", "cat"],
    );
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let _ = tmux(&tmux_env, &["kill-session", "-t", &session]);

    assert_eq!(
        out.status.code(),
        Some(1),
        "add must refuse ({}):\n{stderr}",
        describe_exit(out.status)
    );
    assert!(
        stderr.lines().any(|l| l.starts_with("error:")) && stderr.contains("no agent grid"),
        "the refusal must say why:\n{stderr}"
    );
}
