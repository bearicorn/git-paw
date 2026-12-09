//! `git paw config migrate`: rewrites a version-1 config file in the
//! version-2 layout, keeps its meaning and comments, and refuses a file it
//! cannot migrate without writing anything.
//!
//! Covers the `core-configuration` requirements on `git paw config migrate`.
//! The rewrite itself is unit-tested in `src/config/rewrite_tests.rs` and
//! per mapping row in `config_v2_migration.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use assert_cmd::Command;
use tempfile::TempDir;

use git_paw::config::{PawConfig, repo_config_path};

/// A git repository whose `.git-paw/config.toml` holds `content`, when given.
fn repo_with(content: Option<&str>) -> (TempDir, PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let status = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .expect("git runs");
    assert!(status.success(), "git init");
    let path = repo_config_path(dir.path());
    fs::create_dir_all(path.parent().expect("parent")).expect("config dir");
    if let Some(content) = content {
        fs::write(&path, content).expect("write config");
    }
    (dir, path)
}

/// Runs `git paw config migrate <args>` in `dir` with a throwaway HOME.
fn migrate(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let output = Command::cargo_bin("git-paw")
        .expect("binary")
        .arg("config")
        .arg("migrate")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .env("XDG_CONFIG_HOME", dir.join("home/.config"))
        .output()
        .expect("runs");
    let code = output.status.code().expect("exit code");
    assert!(code == 0 || code == 1, "exit {code}");
    (
        code == 0,
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn snapshot(path: &Path) -> Option<(Vec<u8>, SystemTime)> {
    let bytes = fs::read(path).ok()?;
    let mtime = fs::metadata(path).and_then(|m| m.modified()).ok()?;
    Some((bytes, mtime))
}

fn load(text: &str) -> PawConfig {
    text.parse()
        .unwrap_or_else(|e| panic!("config should load: {e}\n{text}"))
}

/// Scenario: A version-1 repository config is migrated.
#[test]
fn a_version1_repository_config_is_migrated() {
    let old = "[supervisor]\nenabled = true\ntest_command = \"just check\"\n\
               agent_approval = \"manual\"\n\n[supervisor.correction]\nmax_cycles = 3\n";
    let (dir, path) = repo_with(Some(old));

    let (ok, stdout, stderr) = migrate(dir.path(), &[]);

    assert!(ok, "stderr: {stderr}");
    let new = fs::read_to_string(&path).expect("read");
    for needle in [
        "version = 2\n",
        "default_mode = \"coordinated\"\n",
        "[orchestrator.gates]\ntest_command = \"just check\"\n",
        "[workers]\napproval = \"manual\"\n",
        "[drive.correction]\nmax_cycles = 3\n",
    ] {
        assert!(new.contains(needle), "missing {needle:?} in:\n{new}");
    }
    assert!(!new.contains("[supervisor"), "{new}");
    assert_eq!(load(&new), load(old));
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    for needle in [
        ".git-paw/config.toml",
        "supervisor.enabled",
        "supervisor.test_command",
        "supervisor.agent_approval",
        "supervisor.correction",
    ] {
        assert!(stdout.contains(needle), "missing {needle:?} in: {stdout}");
    }
}

/// Scenarios: The version-1 auto keeps its meaning; config migrate writes
/// the key.
#[test]
fn the_command_rewrites_auto_and_writes_the_implied_dashboard() {
    let old = "[broker]\nenabled = true\n\n[supervisor]\nagent_approval = \"auto\"\n\
               test_command = \"just check\"\n";
    let (dir, path) = repo_with(Some(old));

    let (ok, stdout, stderr) = migrate(dir.path(), &[]);

    assert!(ok, "stderr: {stderr}");
    let new = fs::read_to_string(&path).expect("read");
    assert!(
        new.contains("[workers]\napproval = \"accept-edits\"\n"),
        "{new}"
    );
    assert!(new.contains("[dashboard]\nenabled = true\n"), "{new}");
    assert!(new.contains("version = 2\n"), "{new}");
    assert!(stdout.contains("supervisor.agent_approval"), "{stdout}");
    assert!(stdout.contains("accept-edits"), "{stdout}");
    assert_eq!(load(&new), load(old));
}

/// Scenario: A dry run prints the diff only.
#[test]
fn a_dry_run_prints_the_diff_and_writes_nothing() {
    let (dir, path) = repo_with(Some("[supervisor]\ntest_command = \"just check\"\n"));
    let before = snapshot(&path);

    let (ok, stdout, stderr) = migrate(dir.path(), &["--dry-run"]);

    assert!(ok, "stderr: {stderr}");
    assert_eq!(snapshot(&path), before, "the file is untouched");
    let shown = fs::canonicalize(&path).expect("path").display().to_string();
    assert!(
        stdout.contains(&format!("--- {shown}\n+++ {shown}\n")),
        "{stdout}"
    );
    for line in ["-[supervisor]", "+version = 2", "+[orchestrator.gates]"] {
        assert!(
            stdout.lines().any(|l| l == line),
            "missing {line:?} in:\n{stdout}"
        );
    }
    assert!(stdout.contains("@@ -1,"), "{stdout}");
}

/// Scenario: A second run changes nothing.
#[test]
fn a_second_run_says_already_version2_and_changes_nothing() {
    let (dir, path) = repo_with(Some("[supervisor]\ncli = \"claude\"\n"));
    let (ok, _, stderr) = migrate(dir.path(), &[]);
    assert!(ok, "stderr: {stderr}");
    let before = snapshot(&path);

    for args in [&[][..], &["--dry-run"][..]] {
        let (ok, stdout, stderr) = migrate(dir.path(), args);
        assert!(ok, "{args:?} stderr: {stderr}");
        assert_eq!(stdout.lines().count(), 1, "{args:?}: {stdout}");
        assert!(stdout.contains("already config version 2"), "{stdout}");
        assert_eq!(snapshot(&path), before, "{args:?}");
    }
}

/// Scenarios: A conflict is refused; a missing file is refused.
#[test]
fn a_file_it_cannot_migrate_exits_1_and_writes_nothing() {
    for (case, content, needles) in [
        (
            "missing",
            None,
            vec![".git-paw/config.toml", "does not exist"],
        ),
        ("parse error", Some("[supervisor\n"), vec!["parse"]),
        (
            "conflict",
            Some("[supervisor]\ncli = \"a\"\n[orchestrator]\ncli = \"b\"\n"),
            vec!["supervisor.cli", "orchestrator.cli"],
        ),
        (
            "supervisor in version 2",
            Some("version = 2\n[supervisor]\ncli = \"a\"\n"),
            vec!["[supervisor] is not part of config version 2"],
        ),
        (
            "unsupported version",
            Some("version = 9\n"),
            vec!["version 9"],
        ),
    ] {
        for args in [&[][..], &["--dry-run"][..]] {
            let (dir, path) = repo_with(content);
            let before = snapshot(&path);

            let (ok, stdout, stderr) = migrate(dir.path(), args);

            assert!(!ok, "{case} {args:?} should exit 1; stdout: {stdout}");
            assert!(stdout.is_empty(), "{case} {args:?}: {stdout}");
            for needle in &needles {
                assert!(stderr.contains(needle), "{case} {args:?}: {stderr}");
            }
            assert_eq!(snapshot(&path), before, "{case} {args:?}");
        }
    }
}

/// Scenario: The user-level file is migrated by path.
#[test]
fn path_migrates_only_the_named_file() {
    let repo_text = "[supervisor]\ncli = \"repo\"\n";
    let (dir, repo_path) = repo_with(Some(repo_text));
    let user = dir.path().join("home/.config/git-paw/config.toml");
    fs::create_dir_all(user.parent().expect("parent")).expect("user dir");
    fs::write(&user, "[supervisor]\ncli = \"claude\"\n").expect("write user config");
    let before = snapshot(&repo_path);

    let (ok, stdout, stderr) = migrate(dir.path(), &["--path", user.to_str().expect("utf-8")]);

    assert!(ok, "stderr: {stderr}");
    let new = fs::read_to_string(&user).expect("read");
    assert!(new.contains("version = 2\n"), "{new}");
    assert!(new.contains("[orchestrator]\ncli = \"claude\"\n"), "{new}");
    assert!(stdout.contains(&user.display().to_string()), "{stdout}");
    assert_eq!(
        snapshot(&repo_path),
        before,
        "the repository file keeps its bytes"
    );
}
