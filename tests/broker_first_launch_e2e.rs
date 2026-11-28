//! A coordinated launch with the broker starts the broker host before any
//! worktree's `on_create` hook runs, prints `broker ready: <url>` on stderr
//! as soon as it answers, and takes the host down with the session when a
//! hook fails. Real tmux on a private socket, an ephemeral broker port.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command as StdCommand, Stdio};
use std::time::Duration;

use serial_test::serial;

mod helpers;
use helpers::*;

const BIN: &str = env!("CARGO_BIN_EXE_git-paw");

fn pick_broker_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("read local addr")
        .port()
}

/// A coordinated config whose agents run `echo` and whose worktrees run
/// `on_create`.
fn write_config(repo: &Path, port: u16, on_create: &str) {
    let paw_dir = repo.join(".git-paw");
    fs::create_dir_all(&paw_dir).unwrap();
    let on_create = on_create.replace('\\', "\\\\").replace('"', "\\\"");
    fs::write(
        paw_dir.join("config.toml"),
        format!(
            "default_cli = \"echo\"\n\n[broker]\nenabled = true\nport = {port}\n\n\
             [supervisor]\nenabled = true\ncli = \"echo\"\n\n\
             [worktree.hooks]\non_create = \"{on_create}\"\n"
        ),
    )
    .unwrap();
}

/// Spawns `git paw start <mode> --branches a,b` with both output streams
/// appended to `events` — the file the hook also appends to — so the file
/// holds every line in the order it happened.
fn spawn_start(
    repo: &Path,
    home: &Path,
    socket_dir: &Path,
    mode: &str,
    branches: &str,
    events: &Path,
) -> PawChild {
    let open = || {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(events)
            .unwrap()
    };
    let mut cmd = StdCommand::new(BIN);
    cmd.current_dir(repo)
        .args(["start", mode, "--branches", branches])
        .env("TMUX_TMPDIR", socket_dir)
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("GIT_PAW_READINESS_TIMEOUT_MS", "120")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .stdin(Stdio::null())
        .stdout(Stdio::from(open()))
        .stderr(Stdio::from(open()));
    spawn_paw_child(&mut cmd)
}

/// The broker's `GET /status` response, or an empty string when nothing
/// answers on `port`.
fn status_body(port: u16) -> String {
    let Ok(mut stream) = TcpStream::connect(format!("127.0.0.1:{port}")) else {
        return String::new();
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let request =
        format!("GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    let _ = stream.write_all(request.as_bytes());
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response
}

/// Whether a session for this test's socket is still listed by tmux.
fn any_session(socket_dir: &Path) -> bool {
    let sessions = StdCommand::new("tmux")
        .env("TMUX_TMPDIR", socket_dir)
        .args(["list-sessions"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&sessions.stdout).contains("paw-")
}

/// Whether a broker answers `GET /status` on `port` with HTTP 200.
fn broker_answers(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}").parse().unwrap(),
        Duration::from_millis(500),
    ) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let request =
        format!("GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response.starts_with("HTTP/1.1 200")
}

/// POSTs `body` to the broker's `/publish`, returning the HTTP status line.
fn publish(port: u16, body: &str) -> String {
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let request = format!(
        "POST /publish HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response.lines().next().unwrap_or_default().to_string()
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

#[test]
#[serial]
fn the_broker_answers_while_a_slow_hook_runs_and_its_ready_line_comes_first() {
    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let home = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let events = out.path().join("events.log");
    let port = pick_broker_port();
    write_config(
        tr.path(),
        port,
        &format!("echo hook running >> '{}'; sleep 20", events.display()),
    );

    let _child = spawn_start(
        tr.path(),
        home.path(),
        tmux_env.socket_dir(),
        "--unattended",
        "a,b",
        &events,
    );

    assert!(
        wait_until(Duration::from_secs(30), || read(&events)
            .contains("hook running")),
        "the first on_create never started:\n{}",
        read(&events)
    );
    assert!(
        broker_answers(port),
        "the broker must answer while on_create runs:\n{}",
        read(&events)
    );
    let log = read(&events);
    let ready = log
        .find(&format!("broker ready: http://127.0.0.1:{port}"))
        .unwrap_or_else(|| panic!("no broker ready line:\n{log}"));
    let hook = log.find("hook running").unwrap();
    assert!(
        ready < hook,
        "broker ready must precede hook output:\n{log}"
    );

    // A publish right after the ready line succeeds, mid-provisioning.
    let status = publish(
        port,
        r#"{"type":"agent.status","agent_id":"orchestrator-probe","payload":{"status":"working","modified_files":[]}}"#,
    );
    assert_eq!(status, "HTTP/1.1 202 Accepted", "publish must be accepted");
}

#[test]
#[serial]
fn a_failing_hook_takes_the_broker_down_with_the_session() {
    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let home = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let events = out.path().join("events.log");
    let marker = out.path().join("first-hook-ran");
    let port = pick_broker_port();
    // The first worktree's hook succeeds; the second's exits non-zero.
    write_config(
        tr.path(),
        port,
        &format!(
            "if [ -e '{m}' ]; then exit 4; fi; touch '{m}'",
            m = marker.display()
        ),
    );

    let mut child = spawn_start(
        tr.path(),
        home.path(),
        tmux_env.socket_dir(),
        "--supervisor",
        "a,b",
        &events,
    );
    let mut status = None;
    assert!(
        wait_until(Duration::from_secs(60), || {
            status = child.try_wait().ok().flatten();
            status.is_some()
        }),
        "the launch never finished:\n{}",
        read(&events)
    );
    let log = read(&events);
    assert!(!status.unwrap().success(), "the launch must fail:\n{log}");
    assert!(log.contains("broker ready"), "{log}");
    assert!(
        log.lines()
            .any(|l| l.starts_with("error: provisioning b failed:")),
        "the failure must name its step:\n{log}"
    );
    assert!(
        wait_until(Duration::from_secs(5), || !broker_answers(port)),
        "no broker host may remain after the failed launch:\n{log}"
    );
    let sessions = StdCommand::new("tmux")
        .env("TMUX_TMPDIR", tmux_env.socket_dir())
        .args(["list-sessions"])
        .output()
        .unwrap();
    assert!(
        !String::from_utf8_lossy(&sessions.stdout).contains("paw-"),
        "the session must be torn down: {}",
        String::from_utf8_lossy(&sessions.stdout)
    );
}

/// Hook body that sleeps (and says so) only in the worktree of `slow_branch`.
fn hook_slow_in(slow_branch: &str, events: &Path) -> String {
    format!(
        "case \"$(git rev-parse --abbrev-ref HEAD)\" in {slow_branch}) echo hook running >> '{}'; sleep 20;; esac",
        events.display()
    )
}

#[test]
#[serial]
fn each_agent_registers_with_the_broker_as_it_attaches() {
    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let home = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let events = out.path().join("events.log");
    let port = pick_broker_port();
    write_config(tr.path(), port, &hook_slow_in("feat-two", &events));

    let _child = spawn_start(
        tr.path(),
        home.path(),
        tmux_env.socket_dir(),
        "--supervisor",
        "feat-one,feat-two",
        &events,
    );
    assert!(
        wait_until(Duration::from_secs(30), || read(&events)
            .contains("hook running")),
        "the second worktree's hook never started:\n{}",
        read(&events)
    );
    // A registered worktree surfaces its agent in /status once the broker's
    // watcher sees activity there, so make some in the first worktree while
    // the second is still provisioning.
    let worktrees = StdCommand::new("git")
        .current_dir(tr.path())
        .args(["worktree", "list", "--porcelain"])
        .output()
        .unwrap();
    let first = String::from_utf8_lossy(&worktrees.stdout)
        .split("\n\n")
        .find(|block| block.contains("branch refs/heads/feat-one"))
        .and_then(|block| {
            block
                .lines()
                .next()?
                .strip_prefix("worktree ")
                .map(str::to_string)
        })
        .expect("feat-one's worktree");
    fs::write(Path::new(&first).join("activity.txt"), "x").unwrap();
    let mut status = String::new();
    assert!(
        wait_until(Duration::from_secs(10), || {
            status = status_body(port);
            status.contains("\"agent_id\":\"feat-one\"")
        }),
        "the first agent must be registered while the second provisions: {status}"
    );
    assert_eq!(
        read(&events)
            .lines()
            .filter(|l| *l == "hook running")
            .count(),
        1,
        "only the second worktree's hook sleeps"
    );
    assert!(
        !status.contains("\"agent_id\":\"feat-two\""),
        "the second agent registers only once it attaches: {status}"
    );
}

#[test]
#[serial]
fn an_interrupt_during_provisioning_takes_the_session_and_broker_down() {
    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let home = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let events = out.path().join("events.log");
    let port = pick_broker_port();
    write_config(
        tr.path(),
        port,
        &format!("echo hook running >> '{}'; sleep 20", events.display()),
    );

    let mut child = spawn_start(
        tr.path(),
        home.path(),
        tmux_env.socket_dir(),
        "--supervisor",
        "a,b",
        &events,
    );
    assert!(
        wait_until(Duration::from_secs(30), || read(&events)
            .contains("hook running")),
        "the first on_create never started:\n{}",
        read(&events)
    );
    assert!(broker_answers(port));
    // A terminal Ctrl-C signals the whole foreground process group, so the
    // running hook dies too.
    StdCommand::new("kill")
        .args(["-INT", "--", &format!("-{}", child.id())])
        .status()
        .unwrap();
    let mut status = None;
    assert!(
        wait_until(Duration::from_secs(30), || {
            status = child.try_wait().ok().flatten();
            status.is_some()
        }),
        "the launch must exit on SIGINT:\n{}",
        read(&events)
    );
    let log = read(&events);
    assert_eq!(status.unwrap().code(), Some(130), "{log}");
    assert_eq!(log.matches("interrupted").count(), 1, "one message: {log}");
    assert!(
        log.lines().any(|l| l.starts_with("error: interrupted")),
        "the interrupt must be reported as an error: {log}"
    );
    assert!(!log.contains("on_create"), "no hook-failure report: {log}");
    assert!(
        wait_until(Duration::from_secs(5), || !broker_answers(port)),
        "no broker host may remain after the interrupt:\n{}",
        read(&events)
    );
    assert!(
        !any_session(tmux_env.socket_dir()),
        "the session must be torn down"
    );
}

#[test]
#[serial]
fn an_unattended_reattach_to_a_live_session_prints_broker_ready() {
    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let home = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let first = out.path().join("first.log");
    let second = out.path().join("second.log");
    let port = pick_broker_port();
    write_config(tr.path(), port, "true");

    let mut launch = spawn_start(
        tr.path(),
        home.path(),
        tmux_env.socket_dir(),
        "--supervisor",
        "feat-one,feat-two",
        &first,
    );
    assert!(
        wait_until(Duration::from_secs(60), || launch
            .try_wait()
            .ok()
            .flatten()
            .is_some()),
        "the attended launch never returned:\n{}",
        read(&first)
    );
    assert!(broker_answers(port), "{}", read(&first));

    let _drive = spawn_start(
        tr.path(),
        home.path(),
        tmux_env.socket_dir(),
        "--unattended",
        "feat-one,feat-two",
        &second,
    );
    assert!(
        wait_until(Duration::from_secs(30), || read(&second)
            .contains(&format!("broker ready: http://127.0.0.1:{port}"))),
        "a re-attach must print broker ready:\n{}",
        read(&second)
    );
}

#[test]
#[serial]
fn an_unattended_recovery_of_a_stopped_session_prints_broker_ready() {
    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let home = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let first = out.path().join("first.log");
    let second = out.path().join("second.log");
    let port = pick_broker_port();
    write_config(tr.path(), port, "true");

    let mut launch = spawn_start(
        tr.path(),
        home.path(),
        tmux_env.socket_dir(),
        "--supervisor",
        "feat-one,feat-two",
        &first,
    );
    assert!(
        wait_until(Duration::from_secs(60), || launch
            .try_wait()
            .ok()
            .flatten()
            .is_some()),
        "the attended launch never returned:\n{}",
        read(&first)
    );
    let stopped = StdCommand::new(BIN)
        .current_dir(tr.path())
        .args(["stop"])
        .env("TMUX_TMPDIR", tmux_env.socket_dir())
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join(".local/share"))
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        stopped.status.success(),
        "{}",
        String::from_utf8_lossy(&stopped.stderr)
    );
    assert!(wait_until(Duration::from_secs(10), || !broker_answers(
        port
    )));

    let _drive = spawn_start(
        tr.path(),
        home.path(),
        tmux_env.socket_dir(),
        "--unattended",
        "feat-one,feat-two",
        &second,
    );
    assert!(
        wait_until(Duration::from_secs(60), || read(&second)
            .contains(&format!("broker ready: http://127.0.0.1:{port}"))),
        "a recovery must print broker ready:\n{}",
        read(&second)
    );
    assert!(
        read(&second).contains("Recovering session"),
        "{}",
        read(&second)
    );
}

/// Waits up to a minute for `child` to exit and returns its exit status.
fn wait_for_exit(child: &mut PawChild, events: &Path) -> std::process::ExitStatus {
    let mut status = None;
    assert!(
        wait_until(LAUNCH_TIMEOUT, || {
            status = child.try_wait().ok().flatten();
            status.is_some()
        }),
        "the launch never finished:\n{}",
        read(events)
    );
    status.unwrap()
}

#[test]
#[serial]
fn a_broker_that_cannot_start_fails_the_launch_with_a_named_error() {
    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let home = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let events = out.path().join("events.log");
    // A listener that is not a broker holds the configured port.
    let squatter = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = squatter.local_addr().unwrap().port();
    write_config(tr.path(), port, "true");

    let mut child = spawn_start(
        tr.path(),
        home.path(),
        tmux_env.socket_dir(),
        "--coordinated",
        "a",
        &events,
    );
    let status = wait_for_exit(&mut child, &events);
    let log = read(&events);
    assert!(!status.success(), "the launch must fail:\n{log}");
    assert!(
        log.lines()
            .any(|l| l.starts_with("error: broker start-up failed:")),
        "the failure must name its step:\n{log}"
    );
    drop(squatter);
}

/// Makes a directory writable again when dropped.
struct ReadOnly<'a>(&'a Path);

impl Drop for ReadOnly<'_> {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o755));
    }
}

#[test]
#[serial]
fn a_receipt_that_cannot_be_written_fails_the_launch_with_a_named_error() {
    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let home = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let events = out.path().join("events.log");
    // No broker, so nothing but the receipt is written to the sessions
    // directory, which is made read-only.
    let paw_dir = tr.path().join(".git-paw");
    fs::create_dir_all(&paw_dir).unwrap();
    fs::write(
        paw_dir.join("config.toml"),
        "default_cli = \"echo\"\n\n[supervisor]\nenabled = true\ncli = \"echo\"\n",
    )
    .unwrap();
    let data_dir = if cfg!(target_os = "macos") {
        home.path().join("Library/Application Support")
    } else {
        home.path().join(".local/share")
    };
    let sessions = data_dir.join("git-paw/sessions");
    fs::create_dir_all(&sessions).unwrap();
    // Restored on drop, so a failing assertion still leaves a removable dir.
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&sessions, fs::Permissions::from_mode(0o555)).unwrap();
    }
    let read_only = ReadOnly(&sessions);

    let mut child = spawn_start(
        tr.path(),
        home.path(),
        tmux_env.socket_dir(),
        "--coordinated",
        "a",
        &events,
    );
    let status = wait_for_exit(&mut child, &events);
    drop(read_only);
    let log = read(&events);
    assert!(!status.success(), "the launch must fail:\n{log}");
    assert!(
        log.lines()
            .any(|l| l.starts_with("error: receipt write failed:")),
        "the failure must name its step:\n{log}"
    );
    assert!(
        !any_session(tmux_env.socket_dir()),
        "the half-launched session must be torn down"
    );
}
