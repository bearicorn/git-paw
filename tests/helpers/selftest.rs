//! Self-tests of the shared test helpers, compiled into one test binary
//! (`tests/helpers_selftest.rs`) instead of every binary that uses them.

use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use crate::helpers::*;

fn tmux_available() -> bool {
    Command::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn tmux_test_env_sets_expected_env_vars() {
    let env = tmux_test_env();
    let mut cmd = Command::new("/usr/bin/env");
    env.apply(&mut cmd);

    let output = cmd.output().expect("run /usr/bin/env");
    assert!(output.status.success(), "env should succeed");
    let stdout = String::from_utf8(output.stdout).expect("utf8");

    let expected_tmpdir = env
        .socket_dir()
        .to_str()
        .expect("socket_dir is utf8")
        .to_string();
    let tmux_tmpdir_line = stdout
        .lines()
        .find(|line| line.starts_with("TMUX_TMPDIR="))
        .unwrap_or_else(|| panic!("TMUX_TMPDIR missing from child env: {stdout}"));
    assert_eq!(
        tmux_tmpdir_line,
        format!("TMUX_TMPDIR={expected_tmpdir}"),
        "TMUX_TMPDIR should point at the helper's socket_dir"
    );

    assert!(
        !stdout.lines().any(|line| line.starts_with("TMUX=")),
        "TMUX should be removed from child env, got:\n{stdout}"
    );
    assert!(
        !stdout.lines().any(|line| line.starts_with("TMUX_PANE=")),
        "TMUX_PANE should be removed from child env, got:\n{stdout}"
    );
}

/// A process that runs only while the test sets up, so its marker names an
/// owner that is gone by the time the reaper looks.
fn dead_owner_marker() -> String {
    let mut owner = Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("spawn owner");
    let marker = format!(
        "{}\n{}\n",
        owner.id(),
        process_start(owner.id()).expect("ps runs")
    );
    owner.kill().expect("kill owner");
    owner.wait().expect("reap owner");
    marker
}

/// A leaked socket directory owned by `marker`, with a tmux server running
/// one pane. Returns the directory, the socket and the pane's pid.
fn leaked_tmux_server(marker: &str, tag: &str) -> (PathBuf, PathBuf, u32) {
    let dir = socket_base().join(format!("{TMUX_DIR_PREFIX}{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("tmux-test")).expect("create socket dir");
    let socket = dir.join("tmux-test").join("default");
    let tmux = |args: &[&str]| {
        Command::new("tmux")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .arg("-S")
            .arg(&socket)
            .args(args)
            .output()
            .expect("run tmux")
    };
    assert!(
        tmux(&["new-session", "-d", "-s", "leaked", "sleep", "600"])
            .status
            .success(),
        "start the leaked server"
    );
    let pane_pid = String::from_utf8_lossy(
        &tmux(&["display-message", "-p", "-t", "leaked", "#{pane_pid}"]).stdout,
    )
    .trim()
    .parse()
    .expect("pane pid");
    // Written last: any reaper running in parallel skips a directory
    // without a marker, so it cannot tear the server down mid-setup.
    std::fs::write(dir.join(OWNER_MARKER), marker).expect("write marker");
    (dir, socket, pane_pid)
}

fn server_alive(socket: &Path) -> bool {
    Command::new("tmux")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .arg("-S")
        .arg(socket)
        .arg("has-session")
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn an_over_long_socket_path_fails_before_tmux_starts() {
    let sandbox = TempDir::new_in(socket_base()).expect("create sandbox");
    let base = sandbox.path().join("d".repeat(MAX_SOCKET_PATH));
    std::fs::create_dir(&base).expect("create long base");

    let Err(panic) = std::panic::catch_unwind(|| TmuxTestEnv::new_in(&base)) else {
        panic!("an over-long socket path must panic");
    };
    let msg = panic
        .downcast_ref::<String>()
        .expect("panic message is a String");

    assert!(
        msg.contains(base.to_str().expect("utf8 base")),
        "the message names the path: {msg}"
    );
    assert!(
        msg.contains(" bytes, over the 100-byte limit"),
        "the message names the length and the limit: {msg}"
    );
    assert_eq!(
        std::fs::read_dir(&base).expect("read long base").count(),
        0,
        "nothing, and so no tmux socket, is left under the long base"
    );
}

#[test]
fn a_dead_owners_tmux_server_is_reaped() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let (dir, socket, pane_pid) = leaked_tmux_server(&dead_owner_marker(), "dead");

    let _env = TmuxTestEnv::new();

    assert!(
        !server_alive(&socket),
        "the dead owner's server must be killed"
    );
    assert!(!dir.exists(), "the dead owner's socket dir must be removed");
    assert!(
        wait_until(std::time::Duration::from_secs(5), || {
            process_start(pane_pid).is_some_and(|s| s.is_empty())
        }),
        "the dead owner's pane process must exit"
    );
}

#[test]
fn a_dead_owners_child_is_reaped() {
    use std::os::unix::process::CommandExt as _;

    let mut orphan = Command::new("sleep")
        .arg("600")
        .process_group(0)
        .spawn()
        .expect("spawn orphan");
    let dir = std::env::temp_dir().join(CHILDREN_DIR);
    std::fs::create_dir_all(&dir).expect("create test-children dir");
    let record = dir.join(orphan.id().to_string());
    let orphan_start = process_start(orphan.id()).expect("ps runs");
    std::fs::write(&record, format!("{}{orphan_start}\n", dead_owner_marker()))
        .expect("write record");

    drop(spawn_paw_child(&mut Command::new("true")));

    let exited = wait_until(std::time::Duration::from_secs(5), || {
        orphan.try_wait().ok().flatten().is_some()
    });
    if !exited {
        let _ = orphan.kill();
        let _ = orphan.wait();
    }
    assert!(exited, "the dead owner's child must be killed");
    assert!(!record.exists(), "the dead owner's record must be removed");
}

#[test]
fn a_dead_owners_child_without_a_recorded_start_is_left_alone() {
    use std::os::unix::process::CommandExt as _;

    let mut orphan = Command::new("sleep")
        .arg("600")
        .process_group(0)
        .spawn()
        .expect("spawn orphan");
    let dir = std::env::temp_dir().join(CHILDREN_DIR);
    std::fs::create_dir_all(&dir).expect("create test-children dir");
    let record = dir.join(orphan.id().to_string());
    std::fs::write(&record, format!("{}\n", dead_owner_marker())).expect("write record");

    drop(spawn_paw_child(&mut Command::new("true")));

    let alive = matches!(orphan.try_wait(), Ok(None));
    let _ = orphan.kill();
    let _ = orphan.wait();
    let _ = std::fs::remove_file(&record);
    assert!(
        alive,
        "a group the reaper cannot prove it started must not be signalled"
    );
}

#[test]
fn a_live_owners_tmux_server_is_left_alone() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let mut owner = Command::new("sleep")
        .arg("60")
        .spawn()
        .expect("spawn owner");
    let marker = format!(
        "{}\n{}\n",
        owner.id(),
        process_start(owner.id()).expect("ps runs")
    );
    let (dir, socket, _) = leaked_tmux_server(&marker, "live");

    let _env = TmuxTestEnv::new();
    let alive = server_alive(&socket);

    let _ = Command::new("tmux")
        .arg("-S")
        .arg(&socket)
        .arg("kill-server")
        .output();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = owner.kill();
    let _ = owner.wait();
    assert!(alive, "a live owner's server must not be signalled");
}
