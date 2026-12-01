//! Asserts that `git paw start --supervisor --from-specs` with a non-TTY
//! stdin exits cleanly and prints the attach hint.
//!
//! Maps to scenario `Non-TTY --supervisor skips supervisor CLI launch` from
//! from-specs-launch-fixes. (test-coverage-v0-5-0 task 1.2)
//!
//! Behavioural shape: with `Stdio::null()` for stdin (the default for
//! `assert_cmd::Command::output()`), `cmd_supervisor` launches the tmux
//! session detached and returns immediately with the
//! `Coordinated session 'paw-...' launched` + `Attach with: tmux attach -t`
//! hint pair. No interactive supervisor-CLI attach is attempted.

use std::fs;
use std::process::Command as StdCommand;
use std::time::Duration;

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

/// `cli-resolution` "A configured CLI absent on this machine", supervised
/// path: a worker profile launches without a prompt, so a `default_profile`
/// whose CLI does not resolve refuses before any worktree exists.
#[test]
#[serial]
fn supervised_launch_refuses_an_absent_profile_cli_before_any_worktree() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }

    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let _proc_env = tmux_env.apply_to_process();
    let home = TempDir::new().expect("home tempdir");
    let paw_dir = tr.path().join(".git-paw");
    fs::create_dir_all(&paw_dir).expect("create .git-paw");
    fs::write(
        paw_dir.join("config.toml"),
        r#"
default_profile = "fast"

[profiles.fast]
kind = "worker"
description = "fast worker"
cli = "claude-oss-absent"

[supervisor]
enabled = true
cli = "echo"

[clis.echo]
command = "echo"
"#,
    )
    .expect("write config");

    let mut command = cmd();
    tmux_env.apply_assert(&mut command);
    let output = command
        .current_dir(tr.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["start", "--supervisor", "--branches", "feat/a"])
        .timeout(Duration::from_secs(10))
        .output()
        .expect("run start --supervisor --branches");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "the launch must refuse; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("[profiles.fast].cli") && stderr.contains("claude-oss-absent"),
        "the refusal names the key and CLI; stderr:\n{stderr}"
    );
    assert!(
        !paw_dir.join("worktrees").join("feat-a").exists(),
        "no worktree may be created"
    );
}
