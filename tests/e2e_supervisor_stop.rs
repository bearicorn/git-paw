//! E2E observable: `git paw stop` tears down tmux and the broker.
//!
//! Maps to scenarios from supervisor-as-pane:
//!
//! - `Stop kills tmux and broker shuts down` (task 12.4)
//! - `Stop in supervisor mode also terminates auto-approve` (task 12.5)
//!
//! These tests boot a supervisor session in detached mode, observe stop,
//! and assert the side effects. They skip if tmux is unavailable.
//!
//! The broker port is chosen with a process-id offset so concurrent test
//! workers do not collide.

use std::fs;
use std::process::Command as StdCommand;
use std::time::{Duration, Instant};

use assert_cmd::Command;
use serial_test::serial;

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

fn pick_broker_port() -> u16 {
    // Bind an OS-assigned ephemeral port, read it back, then release it so the
    // broker can claim it. Replaces the former `24_000 + (pid % 200)` scheme,
    // which gave only 200 ports keyed on PID and collided across concurrent
    // test runs (F8 root cause). An OS-assigned port is collision-proof at any
    // concurrency. Each call yields a distinct free port.
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("read local addr")
        .port()
}

fn write_supervisor_config(repo: &std::path::Path, port: u16, auto_approve: bool) {
    let paw_dir = repo.join(".git-paw");
    fs::create_dir_all(&paw_dir).expect("create .git-paw");
    let auto = if auto_approve {
        "\n[supervisor.auto_approve]\nenabled = true\n"
    } else {
        ""
    };
    let config = format!(
        r#"
default_cli = "echo"

[broker]
enabled = true
port = {port}

[supervisor]
enabled = true
cli = "echo"
{auto}"#
    );
    fs::write(paw_dir.join("config.toml"), config).expect("write config");
}

fn kill_session(name: &str, tmpdir: &std::path::Path) {
    let _ = StdCommand::new("tmux")
        .env("TMUX_TMPDIR", tmpdir)
        .args(["kill-session", "-t", name])
        .status();
}

fn extract_session_name(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .find(|l| l.contains("tmux attach -t"))
        .and_then(|l| l.split_whitespace().last())
        .map(str::to_string)
}

#[test]
#[serial]
fn stop_kills_tmux_and_shuts_down_broker() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }

    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let _proc_env = tmux_env.apply_to_process();
    let port = pick_broker_port();
    write_supervisor_config(tr.path(), port, false);
    let home = tempfile::TempDir::new().expect("home tempdir");

    // Boot the session.
    let mut start = cmd();
    tmux_env.apply_assert(&mut start);
    let out = start
        .current_dir(tr.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["start", "--supervisor", "--branches", "a,b"])
        .timeout(LAUNCH_TIMEOUT)
        .output()
        .expect("run start");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "start failed ({}); stdout:\n{stdout}\nstderr:\n{}",
        describe_exit(out.status),
        String::from_utf8_lossy(&out.stderr)
    );
    let session_name = extract_session_name(&stdout).expect("session name in stdout");

    // Stand in for a running drive loop's lease: stop must revoke it, so a
    // loop of this instance cannot go on driving a session recovered inside
    // one poll interval. The loop's reaction to a revoked binding is
    // unit-tested in src/supervisor/drive.rs.
    let binding = git_paw::supervisor::loop_binding::binding_path(tr.path());
    std::fs::create_dir_all(binding.parent().expect("binding has a parent"))
        .expect("create .git-paw/tmp");
    std::fs::write(&binding, "{}").expect("stage a binding");

    // Run `git paw stop`.
    let mut stop = cmd();
    tmux_env.apply_assert(&mut stop);
    let stop_out = stop
        .current_dir(tr.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["stop"])
        .timeout(Duration::from_secs(10))
        .output()
        .expect("run stop");
    assert!(
        stop_out.status.success(),
        "stop failed; stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&stop_out.stdout),
        String::from_utf8_lossy(&stop_out.stderr)
    );

    // Within 5 seconds, the broker port must be freshly bindable AND tmux
    // session must be gone. The port check polls a *connect* (refused = no
    // listener), not a *bind*: a fresh bind can spuriously fail while the
    // just-closed broker's port lingers in TCP TIME_WAIT even though the broker
    // is gone, whereas connect is refused as soon as there is no listener — the
    // condition we actually care about, immune to TIME_WAIT (v0.10.0
    // test-isolation hardening). Window widened to absorb teardown under load.
    assert!(!binding.exists(), "stop must revoke the drive-loop binding");

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut port_free = false;
    let mut tmux_gone = false;
    while Instant::now() < deadline {
        if !port_free {
            port_free = std::net::TcpStream::connect_timeout(
                &format!("127.0.0.1:{port}").parse().unwrap(),
                Duration::from_millis(200),
            )
            .is_err();
        }
        if !tmux_gone {
            let has = StdCommand::new("tmux")
                .env("TMUX_TMPDIR", tmux_env.socket_dir())
                .args(["has-session", "-t", &session_name])
                .status()
                .is_ok_and(|s| s.success());
            tmux_gone = !has;
        }
        if port_free && tmux_gone {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    kill_session(&session_name, tmux_env.socket_dir());
    assert!(
        port_free,
        "broker port {port} should be released (no listener) after stop"
    );
    assert!(
        tmux_gone,
        "tmux session {session_name} should be gone after stop"
    );
}

// ---------------------------------------------------------------------------
// `stop_revokes_the_drive_loop_binding` support
//
// This scenario needs a drive loop that is still RUNNING while `stop` executes,
// which the synchronous `assert_cmd` driver above cannot express — hence the
// background-child spawn and the condition-based waits below.
// ---------------------------------------------------------------------------
