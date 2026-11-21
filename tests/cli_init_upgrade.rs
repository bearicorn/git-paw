//! `git paw init` on a repository set up by an older release (`core-init`
//! *Init reconciles a repository set up by an older version*, *Init reports
//! tracked generated files without untracking them*).

use std::path::Path;
use std::process::Command as StdCommand;
use std::time::Duration;

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = StdCommand::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn repo() -> TempDir {
    let tmp = TempDir::new().expect("tempdir");
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    git(tmp.path(), &["config", "user.email", "test@test.com"]);
    git(tmp.path(), &["config", "user.name", "Test"]);
    tmp
}

/// Runs `git paw init` in `root` with an isolated `HOME`; returns
/// `(success, stdout, stderr)`.
fn run_init(root: &Path) -> (bool, String, String) {
    let home = TempDir::new().expect("home");
    let out = Command::cargo_bin("git-paw")
        .expect("binary")
        .current_dir(root)
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .arg("init")
        .timeout(Duration::from_secs(20))
        .output()
        .expect("run git paw init");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn init(root: &Path) -> String {
    let (ok, stdout, stderr) = run_init(root);
    assert!(ok, "git paw init failed:\n{stdout}\n{stderr}");
    stdout
}

// core-init / Scenario: Committed helper copies are reported.
#[test]
#[serial]
fn tracked_helper_copies_are_reported_and_left_in_the_index() {
    let tmp = repo();
    init(tmp.path());
    git(tmp.path(), &["add", "-f", ".git-paw/scripts/broker.sh"]);
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-q", "-m", "setup"]);

    let stdout = init(tmp.path());

    assert!(
        stdout.contains("git rm -r --cached .git-paw/scripts/"),
        "stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("Already initialized. Nothing to do."),
        "the report is not a change:\n{stdout}"
    );
    let tracked = git(tmp.path(), &["ls-files", ".git-paw/scripts/"]);
    assert!(tracked.contains("broker.sh"), "index changed:\n{tracked}");
}

#[test]
#[serial]
fn a_clean_repository_reports_no_tracked_files() {
    let tmp = repo();
    init(tmp.path());
    let stdout = init(tmp.path());
    assert!(!stdout.contains("git rm"), "stdout:\n{stdout}");
}

// core-init / Scenario: A second run is a no-op.
#[test]
#[serial]
fn a_second_run_changes_nothing() {
    let tmp = repo();
    init(tmp.path());
    let snapshot = || {
        let mut files: Vec<(String, Vec<u8>)> = git(
            tmp.path(),
            &[
                "ls-files",
                "-z",
                "--others",
                "--cached",
                "--",
                ".gitignore",
                ".git-paw",
                "AGENTS.md",
            ],
        )
        .split('\0')
        .filter(|f| !f.is_empty())
        .map(|f| {
            (
                f.to_string(),
                std::fs::read(tmp.path().join(f)).unwrap_or_default(),
            )
        })
        .collect();
        files.sort();
        files
    };
    let before = snapshot();

    let stdout = init(tmp.path());

    assert!(
        stdout.contains("Already initialized. Nothing to do."),
        "stdout:\n{stdout}"
    );
    assert_eq!(snapshot(), before);
}

/// Every file under `dir`, with its bytes, sorted by path.
fn tree(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).expect("read dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push((path.clone(), std::fs::read(&path).expect("read")));
            }
        }
    }
    files.sort();
    files
}

// core-init / Scenario: A syntax error stops the render.
#[test]
#[serial]
fn a_config_that_does_not_load_stops_before_rendering() {
    let tmp = repo();
    init(tmp.path());
    let config = tmp.path().join(".git-paw/config.toml");
    std::fs::write(&config, "[broker]\nenabled = \n").expect("break config");
    let config_before = std::fs::read(&config).expect("config");
    let skills = tmp.path().join(".git-paw/skills");
    let skills_before = tree(&skills);
    // An outdated .gitignore is still reconciled, and a missing directory
    // still created.
    std::fs::write(tmp.path().join(".gitignore"), "").expect("empty .gitignore");
    std::fs::remove_dir_all(tmp.path().join(".git-paw/tmp")).expect("remove tmp");

    let (ok, stdout, stderr) = run_init(tmp.path());

    assert!(!ok, "init must fail:\n{stdout}\n{stderr}");
    assert!(
        stderr.contains(".git-paw/config.toml"),
        "the error names the file:\n{stderr}"
    );
    assert_eq!(std::fs::read(&config).expect("config"), config_before);
    assert_eq!(tree(&skills), skills_before);
    assert!(tmp.path().join(".git-paw/tmp").is_dir());
    let gitignore = std::fs::read_to_string(tmp.path().join(".gitignore")).expect(".gitignore");
    assert!(gitignore.contains(".git-paw/scripts/"), "{gitignore}");
}
