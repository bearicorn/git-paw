//! E2E coverage for `preflight-diagnostics`' *Start warns once about tracked
//! generated files*: a launch with committed helper copies prints one stderr
//! warning naming the untrack command, a clean repository prints none, and
//! neither the exit code nor the index changes.
//!
//! Drives the real binary against an isolated tmux socket and `HOME`, with
//! `cat` as the stand-in CLI. Skips when tmux is unavailable.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

mod helpers;
use helpers::*;

const WARNING: &str = "generated files are tracked in the index";

fn tmux_available() -> bool {
    let ok = StdCommand::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("skipping: tmux not available");
    }
    ok
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A test repository renamed to a unique basename, so its derived tmux
/// session name never collides with another test's.
fn unique_repo(tr: &TestRepo, tag: &str) -> PathBuf {
    let name = format!(
        "tracked-{tag}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    );
    let old = tr.path().to_path_buf();
    let renamed = old.parent().expect("sandbox").join(&name);
    fs::rename(&old, &renamed).expect("rename repo");
    renamed
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("free port")
        .port()
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = StdCommand::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A repository whose committed `.git-paw/` holds the config and, when
/// `tracked` is non-empty, those files as an older release left them.
fn repo_with(tr: &TestRepo, tag: &str, tracked: &[&str]) -> PathBuf {
    let repo = unique_repo(tr, tag);
    fs::create_dir_all(repo.join(".git-paw/scripts")).expect(".git-paw");
    fs::write(
        repo.join(".git-paw/config.toml"),
        format!(
            "default_cli = \"cat\"\n\n[broker]\nenabled = true\nport = {}\n\n[clis.cat]\ncommand = \"cat\"\n",
            free_port()
        ),
    )
    .expect("config");
    git(&repo, &["add", ".git-paw/config.toml"]);
    for rel in tracked {
        fs::write(repo.join(rel), "#!/bin/sh\n# an older release\n").expect("copy");
        git(&repo, &["add", "-f", rel]);
    }
    git(&repo, &["commit", "-q", "-m", "setup"]);
    repo
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Runs `git paw start` for two agents, then kills the session it created.
fn start_two_agents(repo: &Path, env: &TmuxTestEnv) -> Run {
    let home = TempDir::new().expect("home");
    let mut c = Command::cargo_bin("git-paw").expect("binary");
    env.apply_assert(&mut c);
    let out = c
        .current_dir(repo)
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["start", "--branches", "a,b", "--cli", "cat"])
        .timeout(Duration::from_secs(60))
        .output()
        .expect("run git paw start");
    let session = format!(
        "paw-{}",
        repo.file_name().unwrap_or_default().to_string_lossy()
    );
    let mut kill = StdCommand::new("tmux");
    env.apply(&mut kill);
    let _ = kill.args(["kill-session", "-t", &session]).status();
    Run {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

// Scenarios: Committed helper copies are named at launch; A clean repository
// launches without the warning; The warning does not change the outcome.
#[test]
#[serial]
fn tracked_helper_copies_warn_once_without_changing_the_launch() {
    if !tmux_available() {
        return;
    }
    let env = tmux_test_env();

    let tr_clean = setup_test_repo();
    let clean = repo_with(&tr_clean, "clean", &[]);
    let clean_run = start_two_agents(&clean, &env);
    assert!(
        !clean_run.stderr.contains(WARNING),
        "stderr:\n{}",
        clean_run.stderr
    );

    let tr_tracked = setup_test_repo();
    let tracked = repo_with(
        &tr_tracked,
        "tracked",
        &[".git-paw/scripts/broker.sh", ".git-paw/scripts/sweep.sh"],
    );
    let index_before = git(&tracked, &["ls-files", "-s"]);
    let run = start_two_agents(&tracked, &env);

    assert_eq!(
        run.stderr.matches(WARNING).count(),
        1,
        "stderr:\n{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("git rm -r --cached .git-paw/scripts/"),
        "stderr:\n{}",
        run.stderr
    );
    assert!(!run.stdout.contains(WARNING), "stdout:\n{}", run.stdout);
    assert_eq!(run.code, clean_run.code, "stderr:\n{}", run.stderr);
    assert_eq!(run.code, Some(0), "stderr:\n{}", run.stderr);
    assert_eq!(git(&tracked, &["ls-files", "-s"]), index_before);
}
