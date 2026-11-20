//! E2E: a `NO_COLOR` set when git-paw launches a session is copied into the
//! session environment on every launch path — a plain start, a supervised
//! start, and recovery of a stopped session — so the dashboard and agents
//! started inside the session see it (`core-terminal-output`, "`NO_COLOR`
//! reaches the dashboard"), and the session's border styling carries text
//! attributes only (`supervisor-launch`, "`NO_COLOR` uses attributes only").
//!
//! Every sandbox starts its tmux server WITHOUT `NO_COLOR` before git-paw
//! runs, so a pass cannot come from a fresh server inheriting git-paw's own
//! environment. The dashboard tests read the colours the dashboard process
//! actually drew, which is what proves the process saw `NO_COLOR`.

use std::fs;
use std::process::Command as StdCommand;
use std::time::Duration;

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

mod helpers;
use helpers::{TestRepo, TmuxTestEnv, setup_test_repo, tmux_test_env, wait_until};

fn tmux_available() -> bool {
    StdCommand::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A repository with its own `HOME` and tmux socket.
struct Sandbox {
    repo: TestRepo,
    tmux: TmuxTestEnv,
    home: TempDir,
}

impl Sandbox {
    fn new(config: &str) -> Self {
        let repo = setup_test_repo();
        let paw_dir = repo.path().join(".git-paw");
        fs::create_dir_all(&paw_dir).expect("create .git-paw");
        fs::write(paw_dir.join("config.toml"), config).expect("write config");
        let sb = Self {
            repo,
            tmux: tmux_test_env(),
            home: TempDir::new().expect("home tempdir"),
        };
        // An already-running server that never saw NO_COLOR.
        let started = StdCommand::new("tmux")
            .env("TMUX_TMPDIR", sb.tmux.socket_dir())
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("NO_COLOR")
            .args(["new-session", "-d", "-s", "preexisting"])
            .status()
            .expect("start tmux server");
        assert!(started.success(), "precondition: a running tmux server");
        sb
    }

    /// The dashboard pane of the git-paw session.
    fn dashboard_pane(&self) -> String {
        let session = self.session_name();
        let panes = self.tmux(&[
            "list-panes",
            "-t",
            &session,
            "-F",
            "#{pane_index}|#{@paw_role}",
        ]);
        let index = panes
            .lines()
            .find_map(|l| l.strip_suffix("|dashboard"))
            .unwrap_or_else(|| panic!("no dashboard pane in {panes:?}"))
            .to_string();
        format!("{session}:0.{index}")
    }

    /// The dashboard pane's screen with its escape sequences, once it has
    /// drawn the Broker log chip row.
    fn dashboard_screen(&self) -> String {
        let pane = self.dashboard_pane();
        let capture = || self.tmux(&["capture-pane", "-e", "-p", "-t", &pane]);
        assert!(
            wait_until(Duration::from_secs(15), || capture().contains("All")),
            "the dashboard never drew its chip row; screen:\n{}",
            capture()
        );
        capture()
    }

    /// Runs `git-paw <args>` in the repository with `no_color` as its
    /// `NO_COLOR`, requiring success; returns stdout.
    fn paw_ok(&self, args: &[&str], no_color: Option<&str>) -> String {
        let mut cmd = Command::cargo_bin("git-paw").expect("binary exists");
        self.tmux.apply_assert(&mut cmd);
        cmd.current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("NO_COLOR");
        if let Some(value) = no_color {
            cmd.env("NO_COLOR", value);
        }
        let out = cmd
            .args(args)
            .timeout(Duration::from_secs(40))
            .output()
            .expect("run git-paw");
        assert!(
            out.status.success(),
            "git paw {args:?} failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// Runs `tmux <args>` on the private socket; returns trimmed stdout.
    fn tmux(&self, args: &[&str]) -> String {
        let out = StdCommand::new("tmux")
            .env("TMUX_TMPDIR", self.tmux.socket_dir())
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args(args)
            .output()
            .expect("run tmux");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// The single git-paw session on the private socket.
    fn session_name(&self) -> String {
        self.tmux(&["list-sessions", "-F", "#{session_name}"])
            .lines()
            .find(|l| l.starts_with("paw-"))
            .unwrap_or_else(|| panic!("no paw- session running"))
            .to_string()
    }

    /// The session environment's `NO_COLOR` line (`NO_COLOR=<v>`, or tmux's
    /// unknown-variable answer, which prints nothing on stdout).
    fn session_no_color(&self) -> String {
        self.tmux(&["show-environment", "-t", &self.session_name(), "NO_COLOR"])
    }
}

impl Sandbox {
    /// The session's value for the tmux option `option`.
    fn option(&self, option: &str) -> String {
        self.tmux(&["show-options", "-v", "-t", &self.session_name(), option])
    }

    /// Asserts the border styles git-paw set carry no colour.
    fn assert_attribute_only_borders(&self) {
        assert_eq!(self.option("pane-active-border-style"), "bold");
        assert_eq!(self.option("pane-border-style"), "default");
        let format = self.option("pane-border-format");
        assert!(format.starts_with("#[bold,reverse]"), "got {format:?}");
        assert!(
            !format.contains("colour") && !format.contains("fg="),
            "got {format:?}"
        );
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = StdCommand::new("tmux")
            .env("TMUX_TMPDIR", self.tmux.socket_dir())
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .arg("kill-server")
            .output();
    }
}

/// The SGR parameters in `screen` that set a colour.
fn colour_sgr_params(screen: &str) -> Vec<String> {
    let mut found = Vec::new();
    for seq in screen.split('\x1b').skip(1) {
        let Some(params) = seq.strip_prefix('[').and_then(|r| r.split_once('m')) else {
            continue;
        };
        for p in params.0.split(';') {
            let colour = p
                .parse::<u16>()
                .is_ok_and(|n| matches!(n, 30..=37 | 38 | 40..=47 | 48 | 90..=97 | 100..=107));
            if colour {
                found.push(p.to_string());
            }
        }
    }
    found
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

/// A plain session with a broker, so it has a dashboard, whose Broker log
/// panel (and its coloured chip row) is shown from the start.
fn with_dashboard() -> String {
    format!(
        "default_cli = \"cat\"\n[clis.cat]\ncommand = \"cat\"\n\
         [broker]\nenabled = true\nport = {}\n\
         [dashboard.broker_log]\ndefault_visible = true\n",
        free_port()
    )
}

const PLAIN: &str = "default_cli = \"cat\"\n[clis.cat]\ncommand = \"cat\"\n";
const SUPERVISED: &str = "default_cli = \"cat\"\n[clis.cat]\ncommand = \"cat\"\n\
                          [supervisor]\nenabled = true\ncli = \"cat\"\n";

#[test]
#[serial]
fn a_plain_start_copies_no_color_into_the_session() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new(PLAIN);
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a"], Some("1"));
    assert_eq!(sb.session_no_color(), "NO_COLOR=1");
    sb.assert_attribute_only_borders();
}

#[test]
#[serial]
fn a_start_without_no_color_leaves_the_session_without_it() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new(PLAIN);
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a"], None);
    assert!(
        !sb.session_no_color().starts_with("NO_COLOR="),
        "got {:?}",
        sb.session_no_color()
    );
    assert!(sb.option("pane-active-border-style").contains("colour45"));
}

#[test]
#[serial]
fn a_supervised_start_copies_no_color_into_the_session() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new(SUPERVISED);
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--supervisor", "--branches", "a"], Some("1"));
    assert_eq!(sb.session_no_color(), "NO_COLOR=1");
    sb.assert_attribute_only_borders();
}

#[test]
#[serial]
fn recovery_copies_the_no_color_set_at_recovery() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new(PLAIN);
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a"], None);
    sb.paw_ok(&["stop"], None);
    sb.paw_ok(&["start"], Some("1"));
    assert_eq!(sb.session_no_color(), "NO_COLOR=1");
}

#[test]
#[serial]
fn supervised_recovery_copies_the_no_color_set_at_recovery() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new(SUPERVISED);
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--supervisor", "--branches", "a"], None);
    sb.paw_ok(&["stop"], None);
    sb.paw_ok(&["start"], Some("1"));
    assert_eq!(sb.session_no_color(), "NO_COLOR=1");
}

// core-terminal-output "NO_COLOR reaches the dashboard", on a tmux server that
// was already running without it.
#[test]
#[serial]
fn the_dashboard_draws_without_colour_under_no_color() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new(&with_dashboard());
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a"], Some("1"));
    let screen = sb.dashboard_screen();
    assert!(
        screen.contains("\x1b["),
        "the capture must carry the dashboard's attributes; got:\n{screen}"
    );
    assert_eq!(
        colour_sgr_params(&screen),
        Vec::<String>::new(),
        "the dashboard drew colours under NO_COLOR; screen:\n{screen:?}"
    );
}

/// The control for the test above: without `NO_COLOR` the same dashboard
/// does draw colour, so the capture can tell the two apart.
#[test]
#[serial]
fn the_dashboard_draws_colour_without_no_color() {
    if !tmux_available() {
        return;
    }
    let sb = Sandbox::new(&with_dashboard());
    let _proc = sb.tmux.apply_to_process();
    sb.paw_ok(&["start", "--cli", "cat", "--branches", "a"], None);
    let screen = sb.dashboard_screen();
    assert!(
        !colour_sgr_params(&screen).is_empty(),
        "expected a coloured chip row; screen:\n{screen:?}"
    );
}
