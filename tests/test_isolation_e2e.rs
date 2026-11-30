//! The Cargo test runner (`scripts/test-runner.sh`) isolates every test
//! process from the caller's tmux server, and a test binary run without it
//! fails before it spawns tmux.
//!
//! Each test drives the runner directly. A harness binary is either a probe
//! script in a temp `deps/` directory, or this test binary re-run with one of
//! its `#[ignore]`d probe tests. The caller's tmux server is an outer server
//! the test owns, named in `TMUX` exactly as a worker pane names its session's
//! server.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use tempfile::TempDir;

mod helpers;
use helpers::{MAX_SOCKET_PATH, TmuxTestEnv, socket_base, socket_path, tmux_test_env, wait_until};

/// Set on a re-run of this binary: the file its probe test writes to.
const PROBE_OUT: &str = "GIT_PAW_ISOLATION_PROBE_OUT";

fn runner() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/test-runner.sh")
}

fn tmux_available() -> bool {
    Command::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A probe script and the file it writes to, in a sandbox that holds both.
struct Probe {
    _sandbox: TempDir,
    path: PathBuf,
    out: PathBuf,
}

impl Probe {
    /// A harness binary as `cargo test` lays it out: `<dir>/deps/probe`.
    fn in_deps(body: &str) -> Self {
        Self::at("deps", body)
    }

    /// A harness binary as Cargo 1.100's build-dir lays it out:
    /// `<dir>/build/<pkg>/<hash>/out/probe`.
    fn in_build_out(body: &str) -> Self {
        Self::at("build/git-paw/0123abcd/out", body)
    }

    /// A binary as `cargo run` lays it out, outside any `deps` directory.
    fn outside_deps(body: &str) -> Self {
        Self::at("debug", body)
    }

    fn at(subdir: &str, body: &str) -> Self {
        use std::os::unix::fs::PermissionsExt as _;

        let sandbox = TempDir::new().expect("create probe sandbox");
        let dir = sandbox.path().join(subdir);
        std::fs::create_dir_all(&dir).expect("create probe dir");
        let out = sandbox.path().join("probe.out");
        let path = dir.join("probe");
        let script = format!("#!/bin/sh\nout='{}'\n{body}\n", out.display());
        std::fs::write(&path, script).expect("write probe");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod probe");
        Self {
            _sandbox: sandbox,
            path,
            out,
        }
    }

    fn output(&self) -> String {
        std::fs::read_to_string(&self.out).unwrap_or_default()
    }
}

/// The value of `name=` in the probe's `name=value` lines.
fn field<'a>(text: &'a str, name: &str) -> &'a str {
    text.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or_else(|| panic!("`{name}=` missing from probe output:\n{text}"))
}

/// A tmux server owned by the test, standing in for the live session's.
struct OuterServer {
    env: TmuxTestEnv,
}

impl OuterServer {
    fn start(session: &str) -> Self {
        let env = tmux_test_env();
        let server = Self { env };
        let out = server.tmux(&["new-session", "-d", "-s", session, "-x", "80", "-y", "24"]);
        assert!(out.status.success(), "start the outer server");
        server
    }

    fn tmux(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new("tmux");
        self.env
            .apply(&mut cmd)
            .args(args)
            .output()
            .expect("run tmux")
    }

    fn text(&self, args: &[&str]) -> String {
        String::from_utf8_lossy(&self.tmux(args).stdout).into_owned()
    }

    /// `TMUX` as a pane on this server sees it.
    fn tmux_var(&self) -> String {
        let pid = self.text(&["display-message", "-p", "#{pid}"]);
        format!(
            "{},{},0",
            socket_path(self.env.socket_dir()).display(),
            pid.trim()
        )
    }

    /// The server's sessions, windows, panes and clients.
    fn snapshot(&self) -> String {
        [
            self.text(&["list-sessions", "-F", "#{session_name}"]),
            self.text(&["list-windows", "-a", "-F", "#{session_name}:#{window_id}"]),
            self.text(&["list-panes", "-a", "-F", "#{session_name}:#{pane_id}"]),
            self.text(&["list-clients", "-F", "#{client_name}"]),
        ]
        .join("--\n")
    }
}

/// A runner invocation as from a shell in a pane of `tmux_var`'s server.
fn run_in_pane(tmux_var: &str, binary: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(runner());
    cmd.arg(binary)
        .args(args)
        .env("TMUX", tmux_var)
        .env("TMUX_PANE", "%0")
        .env("GIT_PAW_BROKER_URL", "http://127.0.0.1:9");
    cmd
}

fn process_alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn assert_runner_dir(dir: &Path) {
    assert_eq!(
        dir.parent(),
        Some(socket_base().as_path()),
        "TMUX_TMPDIR must be under the socket base: {}",
        dir.display()
    );
    assert!(
        dir.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("git-paw-tmux-run.")),
        "TMUX_TMPDIR must be the runner's own directory: {}",
        dir.display()
    );
}

/// Spec: "A test process does not inherit the pane's tmux".
#[test]
fn the_runner_strips_the_inherited_tmux_environment() {
    let probe = Probe::in_deps(
        r#"{
  echo "TMUX=${TMUX-unset}"
  echo "TMUX_PANE=${TMUX_PANE-unset}"
  echo "GIT_PAW_BROKER_URL=${GIT_PAW_BROKER_URL-unset}"
  echo "TMUX_TMPDIR=$TMUX_TMPDIR"
  test -f "$TMUX_TMPDIR/owner.pid" && echo "marker=yes"
} >"$out""#,
    );

    let out = run_in_pane("/tmp/tmux-0/default,1,0", &probe.path, &[])
        .output()
        .expect("run the runner");
    assert!(out.status.success(), "{out:?}");

    let seen = probe.output();
    assert_eq!(field(&seen, "TMUX"), "unset");
    assert_eq!(field(&seen, "TMUX_PANE"), "unset");
    assert_eq!(field(&seen, "GIT_PAW_BROKER_URL"), "unset");
    assert_eq!(
        field(&seen, "marker"),
        "yes",
        "the run's directory is marked"
    );
    let dir = PathBuf::from(field(&seen, "TMUX_TMPDIR"));
    assert_runner_dir(&dir);
    assert!(!dir.exists(), "the run's directory is removed afterwards");
}

/// Spec: "A harness binary in Cargo's build-dir layout is isolated".
#[test]
fn the_runner_isolates_a_harness_binary_in_the_build_dir_layout() {
    let probe =
        Probe::in_build_out(r#"echo "TMUX=${TMUX-unset} TMUX_TMPDIR=$TMUX_TMPDIR" >"$out""#);

    let out = run_in_pane("/tmp/tmux-0/default,1,0", &probe.path, &[])
        .output()
        .expect("run the runner");
    assert!(out.status.success(), "{out:?}");

    let seen = probe.output();
    assert!(seen.starts_with("TMUX=unset "), "{seen}");
    let dir = PathBuf::from(seen.trim().rsplit("TMUX_TMPDIR=").next().unwrap());
    assert_runner_dir(&dir);
}

/// Spec: "A unit test's session lands on the private server".
#[test]
fn a_probe_session_never_reaches_the_server_in_tmux() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let outer = OuterServer::start("outer");
    let before = outer.snapshot();
    let probe = Probe::in_deps(
        r#"tmux new-session -d -s paw-probe -x 80 -y 24 || exit 1
tmux list-sessions -F 'session=#{session_name}' >"$out""#,
    );

    let out = run_in_pane(&outer.tmux_var(), &probe.path, &[])
        .output()
        .expect("run the runner");

    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        field(&probe.output(), "session"),
        "paw-probe",
        "the probe's session is on the runner's private server"
    );
    assert_eq!(outer.snapshot(), before, "the outer server is unchanged");
}

/// Spec: "The runner cleans up and passes the exit status through".
#[test]
fn the_runner_passes_the_status_and_cleans_up() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let probe = Probe::in_deps(
        r#"tmux new-session -d -s paw-status -x 80 -y 24 || exit 1
{
  echo "pid=$(tmux display-message -p '#{pid}')"
  echo "TMUX_TMPDIR=$TMUX_TMPDIR"
} >"$out"
exit 3"#,
    );

    let out = run_in_pane("", &probe.path, &[])
        .env_remove("TMUX")
        .output()
        .expect("run the runner");

    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let seen = probe.output();
    let dir = PathBuf::from(field(&seen, "TMUX_TMPDIR"));
    assert_runner_dir(&dir);
    assert!(!dir.exists(), "the run's directory is removed");
    let pid = field(&seen, "pid");
    assert!(
        wait_until(Duration::from_secs(5), || !process_alive(pid)),
        "the run's tmux server (pid {pid}) must exit"
    );
}

/// Spec: "cargo run is not isolated".
#[test]
fn the_runner_passes_a_cargo_run_binary_through() {
    let probe = Probe::outside_deps(
        r#"{
  echo "TMUX=${TMUX-unset}"
  echo "TMUX_TMPDIR=${TMUX_TMPDIR-unset}"
} >"$out""#,
    );

    let out = run_in_pane("/tmp/tmux-0/default,1,0", &probe.path, &[])
        .env("TMUX_TMPDIR", "/caller/tmpdir")
        .output()
        .expect("run the runner");

    assert!(out.status.success(), "{out:?}");
    let seen = probe.output();
    assert_eq!(field(&seen, "TMUX"), "/tmp/tmux-0/default,1,0");
    assert_eq!(field(&seen, "TMUX_TMPDIR"), "/caller/tmpdir");
}

/// Spec: "A long worktree-local `TMUX_TMPDIR` does not break tmux tests".
#[test]
fn a_long_caller_tmpdir_keeps_socket_paths_short() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let target_tmp = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).expect("create target tmp");
    let mut long = target_tmp.path().to_path_buf();
    while long.as_os_str().len() < 120 {
        long.push("worktree-local-tmp");
    }
    std::fs::create_dir_all(&long).expect("create long tmpdir");
    let out_file = target_tmp.path().join("probe.out");
    let exe = std::env::current_exe().expect("current test binary");

    let out = run_in_pane(
        "",
        &exe,
        &[
            "--exact",
            "probe_starts_tmux_sessions",
            "--ignored",
            "--nocapture",
        ],
    )
    .env_remove("TMUX")
    .env("TMPDIR", &long)
    .env("TMUX_TMPDIR", &long)
    .env(PROBE_OUT, &out_file)
    .output()
    .expect("run the runner");

    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stderr.contains("File name too long") && !stdout.contains("File name too long"),
        "{stdout}\n{stderr}"
    );
    assert!(out.status.success(), "{stdout}\n{stderr}");
    let seen = std::fs::read_to_string(&out_file).expect("probe wrote its sockets");
    let sockets: Vec<&str> = seen.lines().collect();
    assert_eq!(sockets.len(), 2, "both probe sessions started: {seen}");
    for socket in sockets {
        assert!(
            socket.len() <= MAX_SOCKET_PATH,
            "socket path {socket} is {} bytes",
            socket.len()
        );
    }
}

/// Spec: "A test process that was not isolated fails before it spawns tmux"
/// — a test binary run by hand inside a pane.
#[test]
fn an_unisolated_test_binary_refuses_to_spawn_tmux() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let outer = OuterServer::start("outer");
    let before = outer.snapshot();
    let scratch = TempDir::new().expect("create scratch");
    let out_file = scratch.path().join("probe.out");
    let exe = std::env::current_exe().expect("current test binary");

    let out = Command::new(exe)
        .args([
            "--exact",
            "probe_sets_up_a_repo_then_starts_tmux",
            "--ignored",
            "--nocapture",
        ])
        .env("TMUX", outer.tmux_var())
        .env("TMUX_PANE", "%0")
        .env_remove("TMUX_TMPDIR")
        .env(PROBE_OUT, &out_file)
        .output()
        .expect("run the test binary by hand");

    let stdout = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.status.success(), "the probe must fail: {stdout}");
    for needle in [
        "this test process is not isolated from your tmux server",
        "Run tests with `cargo test`",
        "env -u TMUX -u TMUX_PANE TMUX_TMPDIR=",
    ] {
        assert!(stdout.contains(needle), "missing `{needle}` in:\n{stdout}");
    }
    assert!(!out_file.exists(), "the probe stopped before tmux");
    assert_eq!(outer.snapshot(), before, "the outer server is unchanged");
}

/// Spec: "A live paw session does not stop a test".
#[test]
fn a_live_paw_session_does_not_block_setup() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let outer = OuterServer::start("paw-git-paw");
    let before = outer.snapshot();
    let scratch = TempDir::new().expect("create scratch");
    let out_file = scratch.path().join("probe.out");
    let exe = std::env::current_exe().expect("current test binary");

    let out = run_in_pane(
        &outer.tmux_var(),
        &exe,
        &[
            "--exact",
            "probe_sets_up_a_repo_then_starts_tmux",
            "--ignored",
            "--nocapture",
        ],
    )
    .env(PROBE_OUT, &out_file)
    .output()
    .expect("run the runner");

    assert!(
        out.status.success(),
        "setup must proceed: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(
        std::fs::read_to_string(&out_file)
            .expect("probe ran")
            .trim(),
        "started"
    );
    assert_eq!(outer.snapshot(), before, "the live session is unchanged");
}

/// Starts a session the way an in-crate unit test does, with no socket flags.
fn start_plain_session(name: &str) -> Output {
    Command::new("tmux")
        .args(["new-session", "-d", "-s", name, "-x", "80", "-y", "24"])
        .output()
        .expect("run tmux")
}

/// Probe for `a_live_paw_session_does_not_block_setup` and
/// `an_unisolated_test_binary_refuses_to_spawn_tmux`.
#[test]
#[ignore = "a probe the tests above run"]
fn probe_sets_up_a_repo_then_starts_tmux() {
    let Some(out_file) = std::env::var_os(PROBE_OUT) else {
        return;
    };
    let _repo = helpers::setup_test_repo();
    let started = start_plain_session("paw-probe-after-setup");
    assert!(started.status.success(), "{started:?}");
    std::fs::write(out_file, "started\n").expect("write probe output");
}

/// Probe for `a_long_caller_tmpdir_keeps_socket_paths_short`: starts one
/// session on the runner's server and one on a `tmux_test_env` server, and
/// writes each socket path.
#[test]
#[ignore = "a probe the tests above run"]
fn probe_starts_tmux_sessions() {
    let Some(out_file) = std::env::var_os(PROBE_OUT) else {
        return;
    };
    let socket_of = |cmd: &mut Command| {
        let out = cmd
            .args(["display-message", "-p", "#{socket_path}"])
            .output()
            .expect("run tmux");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };

    let started = start_plain_session("paw-long-plain");
    assert!(started.status.success(), "{started:?}");
    let plain = socket_of(&mut Command::new("tmux"));

    let env = tmux_test_env();
    let mut start = Command::new("tmux");
    let started = env
        .apply(&mut start)
        .args([
            "new-session",
            "-d",
            "-s",
            "paw-long-env",
            "-x",
            "80",
            "-y",
            "24",
        ])
        .output()
        .expect("run tmux");
    assert!(started.status.success(), "{started:?}");
    let isolated = socket_of(env.apply(&mut Command::new("tmux")));

    std::fs::write(out_file, format!("{plain}\n{isolated}\n")).expect("write probe output");
}
