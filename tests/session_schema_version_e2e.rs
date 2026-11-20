//! A session file written by a newer git-paw is neither ignored nor
//! overwritten (`session-state`).
//!
//! Each test seeds a `schema_version: 2` session file in an isolated `HOME`
//! and drives the `git-paw` binary against it.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use assert_cmd::Command;
use tempfile::TempDir;

mod helpers;
use helpers::*;

fn sessions_dir_for(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    }
}

/// Writes a `schema_version: 2` session file recording `repo` and returns
/// its path.
fn seed_newer_session(home: &Path, session_name: &str, repo: &Path) -> PathBuf {
    let dir = sessions_dir_for(home);
    fs::create_dir_all(&dir).unwrap();
    let canonical = repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf());
    let doc = serde_json::json!({
        "schema_version": 2,
        "session_name": session_name,
        "repo_path": canonical.to_string_lossy(),
        "project_name": "repo",
        "created_at": "2026-05-01T00:00:00Z",
        "status": "active",
        "worktrees": [],
    });
    let path = dir.join(format!("{session_name}.json"));
    fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    path
}

fn git_paw(repo: &Path, home: &Path, tmux: &TmuxTestEnv, args: &[&str]) -> std::process::Output {
    let mut command = Command::cargo_bin("git-paw").unwrap();
    tmux.apply_assert(&mut command);
    command
        .current_dir(repo)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(args)
        .timeout(Duration::from_secs(30))
        .output()
        .unwrap()
}

fn assert_upgrade_error(output: &std::process::Output, file: &Path) {
    assert!(!output.status.success(), "the command must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let file_named = stderr.contains(&file.display().to_string())
        || stderr.contains(file.file_name().unwrap().to_str().unwrap());
    assert!(file_named, "the error names the file:\n{stderr}");
    assert!(
        stderr.contains("schema_version 2"),
        "found version:\n{stderr}"
    );
    assert!(
        stderr.contains("schema_version 1"),
        "supported version:\n{stderr}"
    );
    assert!(
        stderr.contains("upgrade git-paw"),
        "upgrade hint:\n{stderr}"
    );
}

#[test]
fn status_errors_on_a_newer_session_file_for_this_repo() {
    let repo = setup_test_repo();
    let home = TempDir::new().unwrap();
    let tmux = tmux_test_env();
    let file = seed_newer_session(home.path(), "paw-repo", repo.path());

    let output = git_paw(repo.path(), home.path(), &tmux, &["status"]);

    assert_upgrade_error(&output, &file);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("No session for this repo"),
        "a newer file is not reported as absent:\n{stdout}"
    );
}

#[test]
fn start_fails_and_leaves_a_newer_session_file_byte_identical() {
    let repo = setup_test_repo();
    let home = TempDir::new().unwrap();
    let tmux = tmux_test_env();
    let file = seed_newer_session(home.path(), "paw-repo", repo.path());
    let before = fs::read(&file).unwrap();

    let output = git_paw(
        repo.path(),
        home.path(),
        &tmux,
        &["start", "--cli", "echo", "--branches", "feat/a"],
    );

    assert_upgrade_error(&output, &file);
    assert_eq!(fs::read(&file).unwrap(), before, "the file is untouched");
}

#[test]
fn another_repositorys_newer_session_file_is_skipped() {
    let repo = setup_test_repo();
    let other = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    seed_newer_session(home.path(), "paw-other", other.path());

    let found =
        git_paw::session::find_session_for_repo_in(repo.path(), &sessions_dir_for(home.path()))
            .expect("another repository's newer file is not an error");
    assert!(found.is_none());
}

#[test]
fn saving_never_replaces_a_newer_session_file() {
    let home = TempDir::new().unwrap();
    let repo = TempDir::new().unwrap();
    let file = seed_newer_session(home.path(), "paw-repo", repo.path());
    let before = fs::read(&file).unwrap();
    let dir = sessions_dir_for(home.path());
    let session = git_paw::session::wire::decode_value(serde_json::json!({
        "session_name": "paw-repo",
        "repo_path": repo.path(),
        "project_name": "repo",
        "created_at": "2026-05-01T00:00:00Z",
        "status": "active",
        "worktrees": [],
    }))
    .unwrap();

    let err = git_paw::session::save_session_in(&session, &dir).unwrap_err();

    assert!(err.to_string().contains("upgrade git-paw"), "{err}");
    assert_eq!(fs::read(&file).unwrap(), before);
}

#[test]
fn saving_never_replaces_a_file_whose_schema_version_is_not_an_integer() {
    let home = TempDir::new().unwrap();
    let repo = TempDir::new().unwrap();
    let file = seed_newer_session(home.path(), "paw-repo", repo.path());
    let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let dir = sessions_dir_for(home.path());
    let session = git_paw::session::wire::decode_value(serde_json::json!({
        "session_name": "paw-repo",
        "repo_path": repo.path(),
        "project_name": "repo",
        "created_at": "2026-05-01T00:00:00Z",
        "status": "active",
        "worktrees": [],
    }))
    .unwrap();

    for declared in [serde_json::json!("2"), serde_json::json!(2.0)] {
        doc["schema_version"] = declared.clone();
        fs::write(&file, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        let before = fs::read(&file).unwrap();

        let err = git_paw::session::save_session_in(&session, &dir).unwrap_err();

        assert!(
            err.to_string().contains("upgrade git-paw"),
            "{declared}: {err}"
        );
        assert_eq!(fs::read(&file).unwrap(), before, "{declared}");
    }
}
