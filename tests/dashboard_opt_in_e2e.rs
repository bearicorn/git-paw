//! E2E tests for the opt-in dashboard (`dashboard-usage-view`): a launch has
//! a dashboard pane only when `--dashboard` or `[dashboard] enabled` asks for
//! one and the session runs the broker, and recovery and restart from pause
//! rebuild the dashboard the session recorded, never the one the current
//! flag or config would pick.
//!
//! Every tmux invocation goes through a [`helpers::TmuxTestEnv`] private
//! socket; nothing here touches the default tmux server.

use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command as StdCommand;
use std::time::Duration;

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

mod helpers;
use helpers::{TestRepo, TmuxTestEnv, setup_test_repo, tmux_test_env, wait_until};

fn tmux_available() -> bool {
    which::which("tmux").is_ok()
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

/// The `[broker]` table that runs the host on a free port.
fn broker_on(port: u16) -> String {
    format!("[broker]\nenabled = true\nport = {port}\n")
}

/// One isolated sandbox: a repository, a private tmux socket and a private
/// `HOME` for session state.
struct Sandbox {
    repo: TestRepo,
    tmux: TmuxTestEnv,
    home: TempDir,
    port: u16,
}

impl Sandbox {
    fn new() -> Self {
        let repo = setup_test_repo();
        fs::create_dir_all(repo.path().join(".git-paw")).expect("create .git-paw");
        Self {
            repo,
            tmux: tmux_test_env(),
            home: TempDir::new().expect("home tempdir"),
            port: free_port(),
        }
    }

    /// Writes the repository config: `rest`'s top-level keys, a `cat` CLI,
    /// then `rest`'s tables.
    fn write_config(&self, rest: &str) {
        let split = if rest.starts_with('[') {
            0
        } else {
            rest.find("\n[").map_or(rest.len(), |i| i + 1)
        };
        let (top, tables) = rest.split_at(split);
        fs::write(
            self.repo.path().join(".git-paw").join("config.toml"),
            format!("{top}default_cli = \"cat\"\n[clis.cat]\ncommand = \"cat\"\n{tables}"),
        )
        .expect("write config");
    }

    fn paw(&self, args: &[&str]) -> std::process::Output {
        let mut cmd = Command::cargo_bin("git-paw").expect("binary exists");
        self.tmux.apply_assert(&mut cmd);
        cmd.current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .args(args)
            .timeout(Duration::from_secs(40))
            .output()
            .expect("run git-paw")
    }

    fn paw_ok(&self, args: &[&str]) {
        let out = self.paw(args);
        assert!(
            out.status.success(),
            "git paw {args:?} failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn tmux(&self, args: &[&str]) -> (bool, String) {
        let out = StdCommand::new("tmux")
            .env("TMUX_TMPDIR", self.tmux.socket_dir())
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args(args)
            .output()
            .expect("run tmux");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
        )
    }

    fn session_name(&self) -> String {
        format!("paw-{}", git_paw::git::project_name(self.repo.path()))
    }

    fn session_alive(&self) -> bool {
        self.tmux(&["has-session", "-t", &self.session_name()]).0
    }

    fn has_broker_window(&self) -> bool {
        let (_, out) = self.tmux(&[
            "list-windows",
            "-t",
            &self.session_name(),
            "-F",
            "#{window_name}",
        ]);
        out.lines().any(|w| w == "broker")
    }

    /// Window 0's panes in index order.
    fn panes(&self) -> Vec<Pane> {
        let (_, out) = self.tmux(&[
            "list-panes",
            "-t",
            &format!("{}:0", self.session_name()),
            "-F",
            "#{pane_index}|#{pane_top}|#{pane_height}|#{window_height}|#{pane_title}",
        ]);
        out.lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.splitn(5, '|').collect();
                Some(Pane {
                    index: f.first()?.parse().ok()?,
                    top: f.get(1)?.parse().ok()?,
                    height: f.get(2)?.parse().ok()?,
                    window_height: f.get(3)?.parse().ok()?,
                    title: (*f.get(4)?).to_string(),
                })
            })
            .collect()
    }

    /// Whether pane 0's foreground process is git-paw (the dashboard).
    fn pane0_runs_git_paw(&self) -> bool {
        self.tmux(&[
            "display-message",
            "-p",
            "-t",
            &format!("{}:0.0", self.session_name()),
            "#{pane_current_command}",
        ])
        .1
        .contains("git-paw")
    }

    /// Panes labelled `dashboard`: tmux records no start command for a pane
    /// whose command is typed into it, so the label is the marker.
    fn dashboard_count(&self) -> usize {
        self.panes()
            .iter()
            .filter(|p| p.title == "dashboard")
            .count()
    }

    fn receipt(&self) -> Option<serde_json::Value> {
        find_file(self.home.path(), &format!("{}.json", self.session_name()))
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
    }

    /// How many worktrees git knows for the repository, the main one included.
    fn worktree_count(&self) -> usize {
        let out = StdCommand::new("git")
            .args(["worktree", "list", "--porcelain"])
            .current_dir(self.repo.path())
            .output()
            .expect("git worktree list");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count()
    }
}

#[derive(Debug)]
struct Pane {
    index: usize,
    top: u32,
    height: u32,
    window_height: u32,
    title: String,
}

fn find_file(dir: &std::path::Path, name: &str) -> Option<PathBuf> {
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

/// Asserts window 0 holds exactly `agents` coding panes from index 0 and no
/// dashboard.
fn assert_agents_only(sb: &Sandbox, agents: usize) {
    let panes = sb.panes();
    let indices: Vec<usize> = panes.iter().map(|p| p.index).collect();
    assert_eq!(indices, (0..agents).collect::<Vec<_>>(), "{panes:#?}");
    assert_eq!(sb.dashboard_count(), 0, "no dashboard pane: {panes:#?}");
}

/// Asserts pane 0 is the dashboard, titled `dashboard`, with `agents` coding
/// panes after it.
fn assert_dashboard_then_agents(sb: &Sandbox, agents: usize) {
    let panes = sb.panes();
    assert_eq!(panes.len(), agents + 1, "{panes:#?}");
    assert_eq!(panes[0].title, "dashboard", "{panes:#?}");
    assert!(
        wait_until(Duration::from_secs(10), || sb.pane0_runs_git_paw()),
        "pane 0 runs the dashboard"
    );
    assert_eq!(sb.dashboard_count(), 1, "{panes:#?}");
}

/// broker-runtime "A coordinated session has no dashboard by default" and
/// "A session without a dashboard still runs the host"; supervisor-launch
/// "Coordinated auto-start launches only coding panes by default".
#[test]
#[serial]
fn a_version2_coordinated_launch_has_no_dashboard_but_runs_the_host() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&format!(
        "version = 2\ndefault_mode = \"coordinated\"\n{}",
        broker_on(sb.port)
    ));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&[
        "start",
        "--coordinated",
        "--cli",
        "cat",
        "--branches",
        "a,b,c",
    ]);

    assert_agents_only(&sb, 3);
    assert!(sb.has_broker_window(), "the host still runs");
    let receipt = sb.receipt().expect("receipt");
    assert!(receipt.get("dashboard_pane").is_none(), "{receipt}");

    // Pane 0 is the first agent, no longer the placeholder: in worktree
    // `a`, labelled with its branch, running the configured CLI.
    let worktree_a = receipt["worktrees"]
        .as_array()
        .and_then(|w| w.iter().find(|e| e["branch"] == "a"))
        .and_then(|e| e["worktree_path"].as_str())
        .map_or_else(|| panic!("worktree a recorded: {receipt}"), PathBuf::from);
    let pane0 = format!("{}:0.0", sb.session_name());
    let pane0_format = |format: &str| {
        sb.tmux(&["display-message", "-p", "-t", &pane0, format])
            .1
            .trim()
            .to_string()
    };
    let canonical = |p: &std::path::Path| p.canonicalize().expect("canonicalize");
    assert_eq!(
        canonical(std::path::Path::new(&pane0_format("#{pane_current_path}"))),
        canonical(&worktree_a),
        "pane 0 runs in worktree a"
    );
    assert_eq!(pane0_format("#{@paw_role}"), "a", "pane 0 is branch a");
    assert!(
        wait_until(Duration::from_secs(10), || {
            pane0_format("#{pane_current_command}") == "cat"
        }),
        "pane 0 runs the CLI, not the placeholder: {}",
        pane0_format("#{pane_current_command}")
    );
}

/// broker-runtime "A bare broker session has no dashboard by default".
#[test]
#[serial]
fn a_version2_bare_broker_launch_has_no_dashboard() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&format!("version = 2\n{}", broker_on(sb.port)));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a,b,c"]);

    assert_agents_only(&sb, 3);
}

/// broker-runtime "Broker enabled in bare-start mode adds dashboard as pane
/// 0", "Dashboard pane title" and tmux-orchestration "Two agent panes plus
/// dashboard created": a version-1 broker config implies the dashboard.
#[test]
#[serial]
fn a_version1_broker_config_keeps_its_dashboard() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&broker_on(sb.port));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a,b"]);

    assert_dashboard_then_agents(&sb, 2);
    assert_eq!(sb.receipt().expect("receipt")["dashboard_pane"], 0);
}

/// broker-runtime "The config key enables the dashboard".
#[test]
#[serial]
fn the_config_key_enables_the_dashboard() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&format!(
        "version = 2\n{}[dashboard]\nenabled = true\n",
        broker_on(sb.port)
    ));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a,b,c"]);

    assert_dashboard_then_agents(&sb, 3);
}

/// broker-runtime "The flag enables the dashboard"; supervisor-launch
/// "Supervisor auto-start launches the dashboard and coding panes only".
#[test]
#[serial]
fn the_flag_enables_the_dashboard_on_a_coordinated_launch() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&format!("version = 2\n{}", broker_on(sb.port)));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&[
        "start",
        "--coordinated",
        "--dashboard",
        "--cli",
        "cat",
        "--branches",
        "a,b,c",
    ]);

    assert_dashboard_then_agents(&sb, 3);
}

/// broker-runtime "The flag without a broker fails before launching".
#[test]
#[serial]
fn the_flag_without_a_broker_fails_before_creating_anything() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config("version = 2\n");
    let worktrees_before = sb.worktree_count();
    let _proc = sb.tmux.apply_to_process();
    let out = sb.paw(&[
        "start",
        "--dashboard",
        "--cli",
        "cat",
        "--branches",
        "feat/a",
    ]);

    assert!(!out.status.success(), "the launch must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("[broker] enabled"), "{stderr}");
    assert!(stderr.contains("coordinated"), "{stderr}");
    assert!(!sb.session_alive(), "no tmux session");
    assert!(sb.receipt().is_none(), "no session state");
    assert_eq!(sb.worktree_count(), worktrees_before, "no worktree");
}

/// broker-runtime "The config key without a broker adds no pane" and
/// "Broker disabled produces no dashboard pane".
#[test]
#[serial]
fn the_config_key_without_a_broker_adds_no_pane() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config("version = 2\n[dashboard]\nenabled = true\n");
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a,b,c"]);

    assert_agents_only(&sb, 3);
}

/// tmux-orchestration "A broker session without a dashboard uses the full
/// height": five panes in the first row, one in the second, the two rows
/// sharing the window.
#[test]
#[serial]
fn a_broker_session_without_a_dashboard_uses_the_full_height() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&format!("version = 2\n{}", broker_on(sb.port)));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a,b,c,d,e,f"]);

    assert_agents_only(&sb, 6);
    let panes = sb.panes();
    let first_top = panes[0].top;
    assert!(panes[..5].iter().all(|p| p.top == first_top), "{panes:#?}");
    assert!(
        panes[5].top > first_top,
        "pane 5 starts the second row: {panes:#?}"
    );
    assert!(
        panes[0].height + panes[5].height + 3 >= panes[0].window_height,
        "two rows fill the window, borders aside: {panes:#?}"
    );
    assert!(
        panes[0].height.abs_diff(panes[5].height) <= 2,
        "the rows share the height evenly: {panes:#?}"
    );
}

/// session-state "Recovery of an N-worktree session without a dashboard
/// creates N panes": recovery follows the record, not the config that now
/// enables the dashboard.
#[test]
#[serial]
fn recovery_rebuilds_no_dashboard_for_a_session_that_had_none() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&format!("version = 2\n{}", broker_on(sb.port)));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&[
        "start",
        "--coordinated",
        "--cli",
        "cat",
        "--branches",
        "a,b,c",
    ]);
    sb.paw_ok(&["stop"]);
    sb.write_config(&format!(
        "version = 2\n{}[dashboard]\nenabled = true\n",
        broker_on(sb.port)
    ));

    sb.paw_ok(&["start"]);

    assert_agents_only(&sb, 3);
    assert!(sb.has_broker_window(), "the host is recreated");
}

/// session-state "Session recovery uses original broker config, not current
/// config": a recorded dashboard comes back though the config now disables
/// it.
#[test]
#[serial]
fn recovery_rebuilds_the_recorded_dashboard_whatever_the_config_says() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&format!(
        "version = 2\n{}[dashboard]\nenabled = true\n",
        broker_on(sb.port)
    ));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a,b"]);
    sb.paw_ok(&["stop"]);
    sb.write_config(&format!(
        "version = 2\n{}[dashboard]\nenabled = false\n",
        broker_on(sb.port)
    ));

    sb.paw_ok(&["start"]);

    assert_dashboard_then_agents(&sb, 2);
}

/// broker-runtime "A paused session without a dashboard does not gain one"
/// and "Start against paused session does not respawn CLIs".
#[test]
#[serial]
fn a_paused_session_without_a_dashboard_does_not_gain_one() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&format!("version = 2\n{}", broker_on(sb.port)));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a,b"]);
    let pids = || {
        sb.tmux(&[
            "list-panes",
            "-t",
            &format!("{}:0", sb.session_name()),
            "-F",
            "#{pane_pid}",
        ])
        .1
    };
    let before = pids();
    sb.paw_ok(&["pause"]);
    sb.write_config(&format!(
        "version = 2\n{}[dashboard]\nenabled = true\n",
        broker_on(sb.port)
    ));

    sb.paw_ok(&["start"]);
    // broker-runtime "Start against paused session does not respawn CLIs".
    assert_eq!(
        pids(),
        before,
        "the restart keeps every agent pane's process"
    );

    assert!(
        wait_until(Duration::from_secs(10), || sb
            .receipt()
            .is_some_and(|r| r["status"] == "active")),
        "the session is active again"
    );
    assert_agents_only(&sb, 2);
}

/// broker-dashboard "Dashboard starts and stops cleanly" and "Pressing q
/// exits the dashboard", against a live broker: the dashboard renders its
/// usage panel, `q` ends it, and the broker keeps serving.
#[test]
#[serial]
fn the_dashboard_runs_against_a_live_broker_and_q_leaves_the_broker_serving() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&format!(
        "version = 2\n{}[dashboard]\nenabled = true\n",
        broker_on(sb.port)
    ));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a"]);
    assert_dashboard_then_agents(&sb, 1);

    let pane0 = format!("{}:0.0", sb.session_name());
    let screen = || sb.tmux(&["capture-pane", "-p", "-t", &pane0]).1;
    assert!(
        wait_until(Duration::from_secs(15), || screen()
            .contains("git-paw dashboard")),
        "the dashboard draws its frame:\n{}",
        screen()
    );
    assert!(
        wait_until(Duration::from_secs(15), || screen()
            .contains("exclude your own session")),
        "the usage panel renders:\n{}",
        screen()
    );

    sb.tmux(&["send-keys", "-t", &pane0, "q"]);
    assert!(
        wait_until(Duration::from_secs(10), || !sb.pane0_runs_git_paw()),
        "q ends the dashboard process"
    );
    let client =
        git_paw::broker::client::BrokerClient::new(format!("http://127.0.0.1:{}", sb.port));
    assert!(
        client.status().is_ok(),
        "the broker still serves after the dashboard quits"
    );
}

/// tmux-orchestration "A bare session uses the configured column count",
/// with the dashboard off: `[layout] agents_per_row = 2` puts four agents in
/// two rows of two from pane 0.
#[test]
#[serial]
fn configured_columns_shape_the_rows_without_a_dashboard() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new();
    sb.write_config(&format!(
        "version = 2\n{}[layout]\nagents_per_row = 2\n",
        broker_on(sb.port)
    ));
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a,b,c,d"]);

    assert_agents_only(&sb, 4);
    let panes = sb.panes();
    assert_eq!(
        panes[0].top, panes[1].top,
        "panes 0-1 share the first row: {panes:#?}"
    );
    assert_eq!(
        panes[2].top, panes[3].top,
        "panes 2-3 share the second row: {panes:#?}"
    );
    assert!(panes[2].top > panes[0].top, "two rows: {panes:#?}");
}
