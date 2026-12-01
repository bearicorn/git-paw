//! E2E observable: `cmd_supervisor` launches the dashboard + coding agent
//! panes, and no orchestrator pane.
//!
//! Maps to scenarios from supervisor-launch and session-state (see each
//! test), plus, from boot-block:
//!
//! - `A launched supervisor session carries the governance section`
//! - `A launched supervisor session without governance paths is unchanged`
//!
//! Skips if tmux is unavailable.

use std::fs;
use std::process::Command as StdCommand;

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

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

/// What one supervised launch left behind, captured before its tmux session
/// is killed.
struct Launch {
    status_ok: bool,
    stdout: String,
    stderr: String,
    /// `pane_index|pane_current_path|@paw_role` per pane.
    panes: Vec<(String, String, String)>,
    /// The per-repo discovery file's contents.
    discovery: Option<serde_json::Value>,
    /// The saved session state's contents.
    session_state: Option<serde_json::Value>,
    repo_root: std::path::PathBuf,
}

/// Finds the first file named `name` anywhere under `dir`.
fn find_file(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
    }
    None
}

/// Launches `git paw start --supervisor <args>` with `config` as the repo's
/// `.git-paw/config.toml`, records the panes, discovery file and saved
/// session, then kills the session.
fn launch_supervised(config: &str, args: &[&str]) -> Launch {
    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let _proc_env = tmux_env.apply_to_process();

    let paw_dir = tr.path().join(".git-paw");
    fs::create_dir_all(&paw_dir).expect("create .git-paw");
    fs::write(paw_dir.join("config.toml"), config).expect("write config");

    let home = TempDir::new().expect("home tempdir");
    let mut start = cmd();
    tmux_env.apply_assert(&mut start);
    let out = start
        .current_dir(tr.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["start", "--supervisor"])
        .args(args)
        .timeout(LAUNCH_TIMEOUT)
        .output()
        .expect("run start");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    // A launch killed at its deadline prints nothing of its own: say so.
    let stderr = format!(
        "{}\n[{}]",
        String::from_utf8_lossy(&out.stderr),
        describe_exit(out.status)
    );

    let mut panes = Vec::new();
    let mut discovery = None;
    let mut session_state = None;
    if let Some(session_name) = stdout
        .lines()
        .find(|l| l.contains("tmux attach -t"))
        .and_then(|l| l.split_whitespace().last())
    {
        let list = StdCommand::new("tmux")
            .env("TMUX_TMPDIR", tmux_env.socket_dir())
            .args([
                "list-panes",
                "-t",
                session_name,
                "-F",
                "#{pane_index}|#{pane_current_path}|#{@paw_role}",
            ])
            .output()
            .expect("tmux list-panes");
        panes = String::from_utf8_lossy(&list.stdout)
            .lines()
            .filter_map(|l| {
                let mut parts = l.splitn(3, '|');
                let index = parts.next()?.to_string();
                // Canonicalised while the temp repo still exists.
                let path = std::path::Path::new(parts.next()?)
                    .canonicalize()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                Some((index, path, parts.next()?.to_string()))
            })
            .collect();
        let _ = StdCommand::new("tmux")
            .env("TMUX_TMPDIR", tmux_env.socket_dir())
            .args(["kill-session", "-t", session_name])
            .status();
        let file = format!("{session_name}.json");
        discovery = fs::read_to_string(paw_dir.join("sessions").join(&file))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        session_state = find_file(home.path(), &file)
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok());
    }

    Launch {
        status_ok: out.status.success(),
        stdout,
        stderr,
        panes,
        discovery,
        session_state,
        repo_root: tr.path().canonicalize().expect("canonical repo root"),
    }
}

/// Asserts a two-branch coordinated launch's window, roster and record:
/// with a dashboard, the dashboard at pane 0 (repo root) and the agents at
/// panes 1-2; without one, the agents at panes 0-1. Either way no pane runs
/// an agent at the repo root, no orchestrator entry is written, and the
/// launch names the orchestrator context with the attach hint.
fn assert_two_agent_launch(launch: &Launch, has_dashboard: bool) {
    assert!(
        launch.status_ok,
        "supervisor start failed; stdout:\n{}\nstderr:\n{}",
        launch.stdout, launch.stderr
    );
    let first_agent = usize::from(has_dashboard);
    let indices: Vec<String> = launch.panes.iter().map(|(i, _, _)| i.clone()).collect();
    let expected: Vec<String> = (0..2 + first_agent).map(|i| i.to_string()).collect();
    assert_eq!(indices, expected, "{:?}", launch.panes);
    let root = launch.repo_root.display().to_string();
    if has_dashboard {
        let (_, dash_path, dash_role) = &launch.panes[0];
        assert_eq!(dash_role, "dashboard", "pane 0 is the dashboard");
        assert_eq!(dash_path, &root, "the dashboard runs at the repo root");
    } else {
        assert!(
            launch.panes.iter().all(|(_, _, role)| role != "dashboard"),
            "no dashboard pane: {:?}",
            launch.panes
        );
    }
    for (index, path, role) in &launch.panes[first_agent..] {
        assert!(
            !path.is_empty() && path != &root,
            "agent pane {index} ({role}) must run in its worktree, not the repo root; got {path:?}"
        );
    }

    let discovery = launch.discovery.as_ref().expect("discovery file written");
    let pane_indices: Vec<u64> = discovery["agents"]
        .as_array()
        .expect("agents roster")
        .iter()
        .map(|a| a["pane_index"].as_u64().expect("pane_index"))
        .collect();
    let first = first_agent as u64;
    assert_eq!(
        pane_indices,
        vec![first, first + 1],
        "the roster's first pane"
    );
    assert!(
        discovery.get("orchestrator").is_none(),
        "no orchestrator entry is written: {discovery}"
    );

    let state = launch.session_state.as_ref().expect("session state saved");
    if has_dashboard {
        assert_eq!(state["dashboard_pane"], 0, "dashboard recorded at pane 0");
    } else {
        assert!(state.get("dashboard_pane").is_none(), "{state}");
    }

    assert!(
        launch.stdout.contains(".git-paw/AGENTS.local.md"),
        "the launch names the orchestrator context; stdout:\n{}",
        launch.stdout
    );
    assert!(launch.stdout.contains("tmux attach -t paw-"));
}

/// An ephemeral loopback port, released for the broker to bind.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

/// Scenarios "Supervisor auto-start launches the dashboard and coding panes
/// only", "Supervised start records the dashboard at pane 0", "Pane 0 title
/// is dashboard" and "Launch output names the sidecar": a version-1 config
/// with the broker on implies the dashboard.
#[test]
#[serial]
fn auto_start_launches_the_dashboard_and_agent_panes_only() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let launch = launch_supervised(
        &format!(
            "default_cli = \"cat\"\n\n[supervisor]\nenabled = true\ncli = \"cat\"\n\n\
             [broker]\nenabled = true\nport = {}\n",
            free_port()
        ),
        &["--branches", "a,b"],
    );
    assert_two_agent_launch(&launch, true);
}

// ---------------------------------------------------------------------------
// orchestrator-skill-export: the sidecar is the session context, start
// refreshes the exported skills and announces both paths.
// ---------------------------------------------------------------------------

const ORCHESTRATOR_MD: &str = ".git-paw/skills/orchestrator/SKILL.md";
const CLI_SETUP_MD: &str = ".git-paw/skills/cli-setup/SKILL.md";

/// Runs `git paw <args>` in `root` with `home` as `HOME` and the private tmux
/// socket; returns (success, stdout, stderr).
fn run_paw(
    root: &std::path::Path,
    home: &std::path::Path,
    tmux_env: &TmuxTestEnv,
    args: &[&str],
) -> (bool, String, String) {
    let mut c = cmd();
    tmux_env.apply_assert(&mut c);
    let out = c
        .current_dir(root)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(args)
        .timeout(LAUNCH_TIMEOUT)
        .output()
        .expect("run git paw");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        format!(
            "{}\n[{}]",
            String::from_utf8_lossy(&out.stderr),
            describe_exit(out.status)
        ),
    )
}

/// The session name from a supervised launch's `tmux attach -t` hint.
fn attached_session(stdout: &str) -> String {
    stdout
        .lines()
        .find(|l| l.contains("tmux attach -t"))
        .and_then(|l| l.split_whitespace().last())
        .expect("launch prints the attach hint")
        .to_string()
}

const EXPORT_CONFIG: &str = r#"
default_cli = "echo"

[supervisor]
enabled = true
cli = "echo"
test_command = "make test"
"#;

// supervisor-launch / Scenarios: Session context is rendered to the
// repo-root sidecar; Launch output names both paths; The cli-setup skill
// export is refreshed at start
// core-init / Scenarios: Start re-renders the same bytes for an unchanged
// config; No worktree receives the cli-setup skill
#[test]
#[serial]
fn supervised_launch_writes_the_session_context_and_refreshes_the_exports() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let _proc_env = tmux_env.apply_to_process();
    let home = TempDir::new().expect("home");
    let root = tr.path();
    fs::create_dir_all(root.join(".git-paw")).expect(".git-paw");
    fs::write(root.join(".git-paw/config.toml"), EXPORT_CONFIG).expect("config");

    let (ok, init_out, _) = run_paw(root, home.path(), &tmux_env, &["init"]);
    assert!(ok, "init failed:\n{init_out}");
    let skill_after_init = fs::read(root.join(ORCHESTRATOR_MD)).expect("init wrote SKILL.md");
    let fresh_cli_setup = fs::read(root.join(CLI_SETUP_MD)).expect("init wrote cli-setup");
    fs::write(root.join(CLI_SETUP_MD), "stale local content\n").expect("stale cli-setup");
    let agents_md_before = fs::read(root.join("AGENTS.md")).expect("init wrote AGENTS.md");

    let (ok, stdout, stderr) = run_paw(
        root,
        home.path(),
        &tmux_env,
        &["start", "--supervisor", "--branches", "a"],
    );
    assert!(ok, "start failed:\n{stdout}\n{stderr}");
    let session = attached_session(&stdout);

    // The announcement names both paths.
    assert!(stdout.contains(".git-paw/AGENTS.local.md"), "{stdout}");
    assert!(stdout.contains(ORCHESTRATOR_MD), "{stdout}");

    // The sidecar is the session context: the session's values and a pointer
    // at the skill, never the skill body.
    let sidecar =
        fs::read_to_string(root.join(git_paw::agents::SIDECAR_REL_PATH)).expect("sidecar");
    assert!(sidecar.contains(&session), "session name in the sidecar");
    assert!(
        sidecar.contains("http://127.0.0.1:"),
        "broker URL in the sidecar"
    );
    assert!(sidecar.contains(ORCHESTRATOR_MD));
    assert!(
        !sidecar.contains("## Orchestrator Skills"),
        "no duplicated skill body"
    );

    // The tracked AGENTS.md is untouched by the launch.
    assert_eq!(fs::read(root.join("AGENTS.md")).unwrap(), agents_md_before);

    // Start re-rendered the same bytes init wrote, and refreshed cli-setup.
    assert_eq!(
        fs::read(root.join(ORCHESTRATOR_MD)).unwrap(),
        skill_after_init
    );
    assert_eq!(fs::read(root.join(CLI_SETUP_MD)).unwrap(), fresh_cli_setup);

    // The session's values never reach the exported skill.
    let skill = String::from_utf8(skill_after_init).unwrap();
    assert!(!skill.contains(&session) && !skill.contains("http://"));

    // No worktree receives the exported skills.
    let worktrees = root.join(".git-paw/worktrees");
    if worktrees.is_dir() {
        assert!(
            find_file(&worktrees, "SKILL.md").is_none(),
            "no worktree may carry an exported skill"
        );
    }
}
