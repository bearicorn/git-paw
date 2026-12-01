//! End-to-end tests (real tmux) for the agent-grid shapes only real tmux
//! can check: a 30-row grid fits, a grid too tall for the window fails and
//! leaves no session, and a remove followed by two adds keeps equal-width
//! columns. The grid settings themselves (caps, column counts, the recorded
//! values `add` uses) are unit-tested in `src/surface.rs`, `src/config` and
//! `src/commands/add.rs`.
//!
//! Every test drives the real binary against an isolated tmux socket with
//! `cat` standing in for the agent CLI (it stays alive and reads the boot
//! block as stdin, like a real CLI).

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::{Command as StdCommand, Output};
use std::time::Duration;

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

/// Write the repo config: the `cat` stand-in CLI, the broker on or off, the
/// coordinated tables when `coordinated`, and the given `[layout]` body.
fn write_config(repo: &Path, coordinated: bool, broker: bool, layout: &str) {
    let paw_dir = repo.join(".git-paw");
    fs::create_dir_all(&paw_dir).expect("create .git-paw");
    let mut config = String::from("default_cli = \"cat\"\n\n[clis.cat]\ncommand = \"cat\"\n\n");
    if coordinated {
        config.push_str("[supervisor]\nenabled = true\ncli = \"cat\"\n\n");
    }
    if broker {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("bind ephemeral")
            .local_addr()
            .expect("local_addr")
            .port();
        let _ = write!(config, "[broker]\nenabled = true\nport = {port}\n\n");
    } else {
        config.push_str("[broker]\nenabled = false\n\n");
    }
    if !layout.is_empty() {
        config.push_str("[layout]\n");
        config.push_str(layout);
        config.push('\n');
    }
    fs::write(paw_dir.join("config.toml"), config).expect("write config");
}

/// Run `git paw <args>` in `repo` with an isolated `HOME` and tmux socket.
fn paw(repo: &Path, home: &Path, tmux_env: &TmuxTestEnv, args: &[&str]) -> Output {
    let mut c = Command::cargo_bin("git-paw").expect("binary exists");
    tmux_env.apply_assert(&mut c);
    c.current_dir(repo)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(args)
        .timeout(Duration::from_secs(180))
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

/// `git paw start` with `extra` flags over `branches`; returns the session
/// name from the attach hint.
fn start(
    repo: &Path,
    home: &Path,
    tmux_env: &TmuxTestEnv,
    branches: &[String],
    extra: &[&str],
) -> String {
    let joined = branches.join(",");
    let mut args = vec!["start", "--cli", "cat", "--branches", &joined];
    args.extend_from_slice(extra);
    let out = paw(repo, home, tmux_env, &args);
    assert!(out.status.success(), "start failed; {}", text(&out));
    session_from(&out)
}

fn session_from(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|l| l.contains("tmux attach -t"))
        .and_then(|l| l.split_whitespace().last())
        .expect("session name in start stdout")
        .to_string()
}

fn branches(prefix: &str, count: usize) -> Vec<String> {
    (0..count).map(|i| format!("{prefix}{i}")).collect()
}

fn kill(tmux_env: &TmuxTestEnv, session: &str) {
    let mut c = StdCommand::new("tmux");
    tmux_env.apply(&mut c);
    let _ = c.args(["kill-session", "-t", session]).status();
}

/// One live pane's geometry.
#[derive(Debug, Clone, Copy)]
struct Pane {
    index: usize,
    top: u32,
    width: u32,
}

fn panes(tmux_env: &TmuxTestEnv, session: &str) -> Vec<Pane> {
    let mut c = StdCommand::new("tmux");
    tmux_env.apply(&mut c);
    let out = c
        .args([
            "list-panes",
            "-t",
            session,
            "-F",
            "#{pane_index} #{pane_top} #{pane_width}",
        ])
        .output()
        .expect("tmux list-panes");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace().map(str::parse::<u32>);
            Some(Pane {
                index: usize::try_from(f.next()?.ok()?).ok()?,
                top: f.next()?.ok()?,
                width: f.next()?.ok()?,
            })
        })
        .collect()
}

fn window_width(tmux_env: &TmuxTestEnv, session: &str) -> u32 {
    let mut c = StdCommand::new("tmux");
    tmux_env.apply(&mut c);
    let out = c
        .args([
            "display-message",
            "-p",
            "-t",
            &format!("{session}:0"),
            "#{window_width}",
        ])
        .output()
        .expect("tmux display-message");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("window width")
}

/// The agent rows, top to bottom, as the pane indices in each (agents are
/// every pane from `first_agent`).
fn agent_rows(tmux_env: &TmuxTestEnv, session: &str, first_agent: usize) -> Vec<Vec<usize>> {
    let mut by_top: std::collections::BTreeMap<u32, Vec<usize>> = std::collections::BTreeMap::new();
    for p in panes(tmux_env, session) {
        if p.index >= first_agent {
            by_top.entry(p.top).or_default().push(p.index);
        }
    }
    by_top
        .into_values()
        .map(|mut row| {
            row.sort_unstable();
            row
        })
        .collect()
}

/// Run `body`, killing `session` afterwards whatever happens.
fn with_session(tmux_env: &TmuxTestEnv, session: &str, body: impl FnOnce()) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
    kill(tmux_env, session);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

/// Scenario "A remove followed by two adds keeps equal-width columns"
/// (DV-19): 3 agents, remove one, add two — every agent pane renders within
/// one column of a quarter of the window width, the newest included.
#[test]
#[serial]
fn a_remove_then_two_adds_keeps_equal_width_columns() {
    if !tmux_available() {
        return;
    }
    for (coordinated, removed) in [
        (false, "k0"),
        (false, "k1"),
        (false, "k2"),
        (true, "k1"),
        (true, "k2"),
    ] {
        remove_then_two_adds(coordinated, removed);
    }
}

fn remove_then_two_adds(coordinated: bool, removed: &str) {
    let tr = setup_test_repo();
    write_config(tr.path(), coordinated, true, "");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let extra: &[&str] = if coordinated { &["--coordinated"] } else { &[] };
    let session = start(tr.path(), home.path(), &tmux_env, &branches("k", 3), extra);
    with_session(&tmux_env, &session, || {
        // An odd width whose four-way split leaves a remainder, so the
        // rebalance has to spread it rather than pile it on the last pane.
        let mut resize = StdCommand::new("tmux");
        tmux_env.apply(&mut resize);
        let _ = resize
            .args(["resize-window", "-t", &format!("{session}:0"), "-x", "157"])
            .status();
        let out = paw(
            tr.path(),
            home.path(),
            &tmux_env,
            &["remove", removed, "--force"],
        );
        assert!(out.status.success(), "remove failed; {}", text(&out));
        for branch in ["k3", "k4"] {
            let out = paw(tr.path(), home.path(), &tmux_env, &["add", branch]);
            assert!(out.status.success(), "add {branch} failed; {}", text(&out));
        }

        let width = window_width(&tmux_env, &session);
        let all = panes(&tmux_env, &session);
        let agents: Vec<Pane> = all.iter().copied().filter(|p| p.index >= 1).collect();
        assert_eq!(agents.len(), 4, "four agents: {all:?}");
        // Four columns share the width less the three one-column separators.
        let quarter = (width - 3) / 4;
        let spread = agents.iter().map(|p| p.width).max().unwrap()
            - agents.iter().map(|p| p.width).min().unwrap();
        assert!(
            spread <= 1,
            "coordinated={coordinated} removed={removed}: columns differ by {spread}: {all:?}"
        );
        for p in &agents {
            assert!(
                p.width.abs_diff(quarter) <= 1,
                "coordinated={coordinated} removed={removed}: pane {} is {} columns, a quarter is {quarter}: {all:?}",
                p.index,
                p.width
            );
        }
    });
}

/// Tall grids: 30 agents at one per row launch as 30 rows under the
/// dashboard. New rows are unsized full-width splits, each taking half of the
/// window's height from the rows above; that still fits because the 70 lines
/// under the dashboard hold 30 rows at their two-line minimum (a line and a
/// border), and the height pass then evens them out.
#[test]
#[serial]
fn thirty_one_pane_rows_launch() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        false,
        true,
        "agents_per_row = 1\nmax_agents = 30",
    );
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let session = start(tr.path(), home.path(), &tmux_env, &branches("t", 30), &[]);
    with_session(&tmux_env, &session, || {
        assert_eq!(
            agent_rows(&tmux_env, &session, 1).len(),
            30,
            "30 agent rows"
        );
    });
}

/// A grid the window cannot hold — 40 one-pane rows under the dashboard on
/// the 140-line launch canvas — fails the launch with an error naming both
/// settings, and leaves no half-built session behind (design D4).
#[test]
#[serial]
fn a_grid_too_tall_for_the_window_fails_and_leaves_no_session() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        false,
        true,
        "agents_per_row = 1\nmax_agents = 40",
    );
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let joined = branches("z", 40).join(",");
    let out = paw(
        tr.path(),
        home.path(),
        &tmux_env,
        &["start", "--cli", "cat", "--branches", &joined],
    );
    let mut ls = StdCommand::new("tmux");
    tmux_env.apply(&mut ls);
    let sessions = ls
        .args(["list-sessions", "-F", "#{session_name}"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    for name in sessions.lines() {
        kill(&tmux_env, name);
    }

    assert!(
        !out.status.success(),
        "the launch must fail; {}",
        text(&out)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("max_agents = 40") && stderr.contains("agents_per_row = 1"),
        "the error names both settings; {}",
        text(&out)
    );
    assert!(
        !sessions.lines().any(|s| s.starts_with("paw-")),
        "no half-built session may be left: {sessions:?}"
    );
}
