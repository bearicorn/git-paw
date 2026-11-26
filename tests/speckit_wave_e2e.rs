//! End-to-end tests for the Spec Kit all-specs wave: by default
//! `--from-all-specs` takes only the first open feature and names the rest
//! as held; `[specs] wave = "all-features"` takes every feature; a named
//! `--specs` selection is not narrowed. All runs use `--dry-run`.

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use tempfile::TempDir;

mod helpers;
use helpers::*;

/// A committed Spec Kit project with three features, each with an open
/// phase 1, and `extra` appended to the `[specs]` table.
fn three_feature_repo(extra: &str) -> TestRepo {
    let tr = setup_test_repo();
    let paw_dir = tr.path().join(".git-paw");
    fs::create_dir_all(&paw_dir).unwrap();
    fs::write(
        paw_dir.join("config.toml"),
        format!(
            "default_cli = \"echo\"\n\n[specs]\ntype = \"speckit\"\ndir = \"specs\"\n{extra}\n\n\
             [clis.echo]\ncommand = \"echo\"\ndisplay_name = \"Echo\"\n"
        ),
    )
    .unwrap();
    for (feature, task) in [
        ("001-setup", "Scaffold the app"),
        ("002-voting", "Add the voting model"),
        ("003-users", "Add the user model"),
    ] {
        let dir = tr.path().join("specs").join(feature);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("tasks.md"),
            format!("## Phase 1: Setup\n- [ ] T001 {task}\n"),
        )
        .unwrap();
    }
    commit_all(tr.path());
    tr
}

fn commit_all(repo: &Path) {
    for args in [&["add", "."][..], &["commit", "-m", "specs"][..]] {
        std::process::Command::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .unwrap();
    }
}

/// Runs `git paw start <args> --cli echo --dry-run` in `repo`; returns
/// (stdout, stderr), asserting success.
fn dry_run(repo: &Path, args: &[&str]) -> (String, String) {
    let home = TempDir::new().unwrap();
    let output = Command::cargo_bin("git-paw")
        .unwrap()
        .current_dir(repo)
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .arg("start")
        .args(args)
        .args(["--cli", "echo", "--dry-run"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    (stdout, stderr)
}

#[test]
fn only_the_first_open_feature_launches() {
    let tr = three_feature_repo("");
    let (stdout, stderr) = dry_run(tr.path(), &["--from-all-specs"]);
    assert!(stdout.contains("phase/001-setup-setup"), "{stdout}");
    assert!(!stdout.contains("phase/002-voting"), "{stdout}");
    assert!(!stdout.contains("phase/003-users"), "{stdout}");
    assert!(
        stderr.contains("held: 002-voting (phase 1: Setup)"),
        "{stderr}"
    );
    assert!(
        stderr.contains("held: 003-users (phase 1: Setup)"),
        "{stderr}"
    );
}

#[test]
fn all_features_restores_the_full_wave() {
    let tr = three_feature_repo("wave = \"all-features\"");
    let (stdout, stderr) = dry_run(tr.path(), &["--from-all-specs"]);
    for branch in [
        "phase/001-setup-setup",
        "phase/002-voting-setup",
        "phase/003-users-setup",
    ] {
        assert!(stdout.contains(branch), "{branch}: {stdout}");
    }
    assert!(!stderr.contains("held:"), "{stderr}");
}

#[test]
fn a_named_selection_is_not_narrowed() {
    let tr = three_feature_repo("");
    let (stdout, stderr) = dry_run(tr.path(), &["--specs", "002-voting"]);
    assert!(stdout.contains("phase/002-voting-setup"), "{stdout}");
    assert!(!stdout.contains("phase/001-setup"), "{stdout}");
    assert!(!stderr.contains("held:"), "{stderr}");
}

#[test]
fn a_phase_of_only_human_tasks_launches_nothing_and_says_why() {
    let tr = three_feature_repo("");
    fs::write(
        tr.path().join("specs/001-setup/tasks.md"),
        "## Phase 1: Setup\n- [ ] T010 [HUMAN] [P] Approve copy\n",
    )
    .unwrap();
    commit_all(tr.path());
    let home = TempDir::new().unwrap();
    let output = Command::cargo_bin("git-paw")
        .unwrap()
        .current_dir(tr.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["start", "--from-all-specs", "--cli", "echo", "--dry-run"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stdout}\n{stderr}");
    assert!(!stdout.contains("001-setup"), "{stdout}");
    assert!(
        stderr.contains("waiting on a human: 001-setup (T010)"),
        "{stderr}"
    );
    assert!(
        stderr.contains("the current wave waits on a human"),
        "{stderr}"
    );
}
