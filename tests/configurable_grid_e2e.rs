//! End-to-end tests (real tmux) for `tmux-orchestration` "Agent grid
//! dimensions are configurable" and `git-add-remove-branch` "Pane spawn with
//! grid re-tiling": `[layout] max_agents` / `agents_per_row`, the
//! `start --max-agents` flag, the session's recorded grid settings, and the
//! equal-width re-tile after a remove and two adds.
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

fn receipt_path(home: &Path, session: &str) -> std::path::PathBuf {
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    };
    dir.join(format!("{session}.json"))
}

fn edit_receipt(home: &Path, session: &str, edit: impl FnOnce(&mut serde_json::Value)) {
    let path = receipt_path(home, session);
    let raw = fs::read_to_string(&path).expect("read receipt");
    let mut value: serde_json::Value = serde_json::from_str(&raw).expect("parse receipt");
    edit(&mut value);
    fs::write(&path, serde_json::to_string_pretty(&value).expect("json")).expect("write receipt");
}

/// Pad the receipt's worktree list to `total` so a cap can be exercised
/// without that many live panes: `add` checks the cap before it touches any
/// of them.
fn pad_worktrees(home: &Path, session: &str, total: usize) {
    edit_receipt(home, session, |v| {
        let wts = v["worktrees"].as_array_mut().expect("worktrees");
        for i in wts.len()..total {
            wts.push(serde_json::json!({
                "branch": format!("feat/pad-{i}"),
                "worktree_path": format!("/nonexistent/pad-{i}"),
                "cli": "cat",
                "branch_created": false,
            }));
        }
    });
}

/// Run `body`, killing `session` afterwards whatever happens.
fn with_session(tmux_env: &TmuxTestEnv, session: &str, body: impl FnOnce()) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
    kill(tmux_env, session);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

/// Scenario "Config raises the cap": `[layout] max_agents = 30` lets a
/// coordinated session start 28 agents, past the default 25.
#[test]
#[serial]
fn a_raised_config_cap_launches_28_agents() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), true, false, "max_agents = 30");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let session = start(
        tr.path(),
        home.path(),
        &tmux_env,
        &branches("a", 28),
        &["--coordinated"],
    );
    with_session(&tmux_env, &session, || {
        assert_eq!(
            panes(&tmux_env, &session).len(),
            28,
            "28 agents, no dashboard without the broker"
        );
    });
}

/// Scenario "Flag overrides config for one launch": `--max-agents 12` admits
/// 12 agents under `[layout] max_agents = 10`, and the session records 12.
#[test]
#[serial]
fn the_flag_overrides_the_config_cap() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), true, false, "max_agents = 10");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let session = start(
        tr.path(),
        home.path(),
        &tmux_env,
        &branches("b", 12),
        &["--coordinated", "--max-agents", "12"],
    );
    with_session(&tmux_env, &session, || {
        assert_eq!(
            panes(&tmux_env, &session).len(),
            12,
            "12 agents, no dashboard without the broker"
        );
        let raw = fs::read_to_string(receipt_path(home.path(), &session)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["grid"]["max_agents"], 12, "receipt: {raw}");
        assert_eq!(v["grid"]["agents_per_row"], 5, "receipt: {raw}");
    });
}

/// Scenario "Zero is rejected": `agents_per_row = 0` fails the launch at
/// config load, naming the key, before any session exists. `--max-agents 0`
/// is a usage error.
#[test]
#[serial]
fn a_zero_setting_is_rejected() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), false, false, "agents_per_row = 0");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let out = paw(
        tr.path(),
        home.path(),
        &tmux_env,
        &["start", "--cli", "cat", "--branches", "a"],
    );
    assert!(!out.status.success(), "a zero column count must fail");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("agents_per_row"),
        "the error names the key; {}",
        text(&out)
    );

    write_config(tr.path(), false, false, "");
    let out = paw(
        tr.path(),
        home.path(),
        &tmux_env,
        &[
            "start",
            "--cli",
            "cat",
            "--branches",
            "a",
            "--max-agents",
            "0",
        ],
    );
    assert_eq!(out.status.code(), Some(2), "a usage error; {}", text(&out));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--max-agents"),
        "{}",
        text(&out)
    );
}

/// Scenario "add uses the session's recorded settings": a session launched
/// with `--max-agents 12` holding 12 agents refuses a thirteenth with the cap
/// error naming 12, though the config now says 25 — and creates nothing.
#[test]
#[serial]
fn add_refuses_at_the_recorded_cap_despite_a_raised_config() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), false, false, "");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let session = start(
        tr.path(),
        home.path(),
        &tmux_env,
        &branches("c", 2),
        &["--max-agents", "12"],
    );
    with_session(&tmux_env, &session, || {
        pad_worktrees(home.path(), &session, 12);
        write_config(tr.path(), false, false, "max_agents = 25");
        let before = panes(&tmux_env, &session).len();

        let out = paw(tr.path(), home.path(), &tmux_env, &["add", "thirteenth"]);
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!out.status.success(), "{}", text(&out));
        assert!(
            stderr.contains("maximum is 12"),
            "the cap error names the recorded 12; stderr:\n{stderr}"
        );
        assert_eq!(panes(&tmux_env, &session).len(), before, "no pane created");
        assert!(
            !tr.path().parent().unwrap().join("repo-thirteenth").exists(),
            "no worktree created"
        );
    });
}

/// Scenario "Recovery ignores a lowered cap": a stopped 20-agent session is
/// rebuilt in full after the config cap drops to 10.
#[test]
#[serial]
fn recovery_rebuilds_past_a_lowered_cap() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), false, false, "");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let session = start(tr.path(), home.path(), &tmux_env, &branches("d", 20), &[]);
    // The tmux session dies under a receipt that still says active: the next
    // `start` recovers it.
    kill(&tmux_env, &session);
    write_config(tr.path(), false, false, "max_agents = 10");

    // Recovery ends by attaching, which fails without a terminal; the rebuilt
    // session is what this test inspects.
    let _ = paw(tr.path(), home.path(), &tmux_env, &["start"]);
    with_session(&tmux_env, &session, || {
        assert_eq!(
            panes(&tmux_env, &session).len(),
            20,
            "all 20 agent panes rebuilt"
        );
    });
}

/// Scenario "Older session files use the defaults": a session file with no
/// grid field re-tiles `add` at 5 columns, though the config says 3.
#[test]
#[serial]
fn an_older_session_file_adds_with_the_default_columns() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), false, false, "agents_per_row = 3");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let session = start(tr.path(), home.path(), &tmux_env, &branches("e", 3), &[]);
    with_session(&tmux_env, &session, || {
        edit_receipt(home.path(), &session, |v| {
            v.as_object_mut().unwrap().remove("grid");
        });
        let out = paw(tr.path(), home.path(), &tmux_env, &["add", "e3"]);
        assert!(out.status.success(), "add failed; {}", text(&out));
        assert_eq!(
            agent_rows(&tmux_env, &session, 0),
            vec![vec![0, 1, 2, 3]],
            "the fourth agent joins the first row of up to 5"
        );
    });
}

/// Scenario "Bare sessions use the same grid settings": `max_agents = 2`
/// refuses a bare launch of 3 branches with the effective cap in the error.
#[test]
#[serial]
fn a_bare_launch_over_the_configured_cap_is_refused() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), false, false, "max_agents = 2");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let out = paw(
        tr.path(),
        home.path(),
        &tmux_env,
        &["start", "--cli", "cat", "--branches", "f0,f1,f2"],
    );
    assert!(!out.status.success(), "{}", text(&out));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("3 agents requested") && stderr.contains("maximum is 2"),
        "the error names the effective cap; {}",
        text(&out)
    );
    assert!(
        !tr.path().parent().unwrap().join("repo-f0").exists(),
        "no worktree created"
    );
}

/// Scenario "A bare session uses the configured column count": with
/// `agents_per_row = 3`, 5 bare agents under the dashboard lay out as a row
/// of 3 (panes 1-3) and a row of 2 (panes 4-5), each row equal-width.
#[test]
#[serial]
fn a_bare_session_lays_out_rows_of_the_configured_width() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), false, true, "agents_per_row = 3");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let session = start(tr.path(), home.path(), &tmux_env, &branches("g", 5), &[]);
    with_session(&tmux_env, &session, || {
        assert_eq!(
            agent_rows(&tmux_env, &session, 1),
            vec![vec![1, 2, 3], vec![4, 5]]
        );
        let widths = panes(&tmux_env, &session);
        for row in [&[1, 2, 3][..], &[4, 5][..]] {
            let w: Vec<u32> = widths
                .iter()
                .filter(|p| row.contains(&p.index))
                .map(|p| p.width)
                .collect();
            let spread = w.iter().max().unwrap() - w.iter().min().unwrap();
            assert!(spread <= 1, "row {row:?} is equal-width: {widths:?}");
        }
    });
}

/// Scenario "Re-tile uses the recorded column count": a session launched with
/// 3 columns starts a second row for its fourth agent, though the config has
/// since been edited to 5.
#[test]
#[serial]
fn add_retiles_with_the_recorded_column_count() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), false, true, "agents_per_row = 3");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let session = start(tr.path(), home.path(), &tmux_env, &branches("h", 3), &[]);
    with_session(&tmux_env, &session, || {
        write_config(tr.path(), false, true, "agents_per_row = 5");
        let out = paw(tr.path(), home.path(), &tmux_env, &["add", "h3"]);
        assert!(out.status.success(), "add failed; {}", text(&out));
        assert_eq!(
            agent_rows(&tmux_env, &session, 1),
            vec![vec![1, 2, 3], vec![4]],
            "the fourth agent starts a second row"
        );
    });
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

/// Wide rows: 12 agents with `agents_per_row = 12` launch as one equal-width
/// row. Each in-row split must size the new pane for the panes still to come;
/// halving the newest pane every time ran out of columns by the tenth.
#[test]
#[serial]
fn a_row_of_twelve_panes_launches() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), false, true, "agents_per_row = 12");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let session = start(tr.path(), home.path(), &tmux_env, &branches("w", 12), &[]);
    with_session(&tmux_env, &session, || {
        let rows = agent_rows(&tmux_env, &session, 1);
        assert_eq!(rows, vec![(1..=12).collect::<Vec<_>>()], "one row of 12");
        let widths: Vec<u32> = panes(&tmux_env, &session)
            .iter()
            .filter(|p| p.index >= 1)
            .map(|p| p.width)
            .collect();
        let spread = widths.iter().max().unwrap() - widths.iter().min().unwrap();
        assert!(spread <= 1, "the row is equal-width: {widths:?}");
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

/// `start --max-agents` against a session that already exists is not
/// applied: the revive says so and names the cap the session keeps.
#[test]
#[serial]
fn max_agents_on_an_existing_session_is_reported_as_not_applied() {
    if !tmux_available() {
        return;
    }
    let tr = setup_test_repo();
    write_config(tr.path(), false, false, "");
    let home = TempDir::new().unwrap();
    let tmux_env = tmux_test_env();

    let session = start(tr.path(), home.path(), &tmux_env, &branches("m", 2), &[]);
    with_session(&tmux_env, &session, || {
        // Reviving ends by attaching, which fails without a terminal; the
        // notice comes first.
        let out = paw(
            tr.path(),
            home.path(),
            &tmux_env,
            &["start", "--max-agents", "3"],
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("--max-agents 3 was not applied") && stderr.contains("(25)"),
            "the revive reports the flag as not applied; {}",
            text(&out)
        );
    });
}
