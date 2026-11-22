//! `--coordinated` / `--bare` and their deprecated spellings, end to end.
//!
//! Covers `cli-parsing` *--supervisor and --no-supervisor are deprecated
//! aliases* (help and completions) and the `core-deprecation` scenarios "A
//! deprecated flag warns once", "An alias warns and still works" and "No
//! warning without use".

use std::path::Path;

use assert_cmd::Command;

mod helpers;
use helpers::*;

fn git_paw(dir: &Path, home: &Path, args: &[&str]) -> std::process::Output {
    Command::cargo_bin("git-paw")
        .expect("binary exists")
        .current_dir(dir)
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env_remove("XDG_DATA_HOME")
        .output()
        .expect("git paw runs")
}

fn deprecation_lines(stderr: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stderr)
        .lines()
        .filter(|l| l.starts_with("warning:") && l.contains("deprecated"))
        .map(str::to_string)
        .collect()
}

fn dry_run(mode_flag: &str) -> Vec<&str> {
    vec![
        "start",
        mode_flag,
        "--cli",
        "echo",
        "--branches",
        "feat/a",
        "--dry-run",
    ]
}

#[test]
fn an_alias_warns_once_and_matches_the_canonical_flag() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();

    let alias = git_paw(repo.path(), home.path(), &dry_run("--no-supervisor"));
    let canonical = git_paw(repo.path(), home.path(), &dry_run("--bare"));

    assert_eq!(alias.stdout, canonical.stdout);
    assert_eq!(alias.status.code(), canonical.status.code());
    let lines = deprecation_lines(&alias.stderr);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(lines[0].contains("--no-supervisor"), "{}", lines[0]);
    assert!(lines[0].contains("0.21.0"), "{}", lines[0]);
    assert!(lines[0].contains("--bare"), "{}", lines[0]);
    assert!(deprecation_lines(&canonical.stderr).is_empty());
}

#[test]
fn the_supervisor_alias_names_its_replacement() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();

    let out = git_paw(repo.path(), home.path(), &dry_run("--supervisor"));
    let lines = deprecation_lines(&out.stderr);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(lines[0].contains("--supervisor"), "{}", lines[0]);
    assert!(lines[0].contains("--coordinated"), "{}", lines[0]);
}

#[test]
fn no_warning_without_use() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();
    let config = repo.path().join(".git-paw").join("config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(
        &config,
        "version = 2\ndefault_mode = \"bare\"\n[orchestrator.gates]\ntest_command = \"true\"\n",
    )
    .unwrap();

    let out = git_paw(repo.path(), home.path(), &dry_run("--coordinated"));
    assert!(
        deprecation_lines(&out.stderr).is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn help_and_completions_hide_the_deprecated_spellings() {
    let home = tempfile::tempdir().unwrap();
    let help = git_paw(home.path(), home.path(), &["start", "--help"]);
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(
        help.contains("--coordinated") && help.contains("--bare"),
        "{help}"
    );
    assert!(
        !help.to_lowercase().contains("supervisor"),
        "start --help must not say supervisor:\n{help}"
    );

    for shell in ["bash", "zsh", "fish"] {
        let out = git_paw(home.path(), home.path(), &["completions", shell]);
        assert!(out.status.success(), "completions {shell}");
        let script = String::from_utf8_lossy(&out.stdout);
        assert!(
            script.contains("coordinated"),
            "{shell} completes --coordinated"
        );
        assert!(
            !script.contains("no-supervisor") && !script.contains("--supervisor"),
            "{shell} completions must not offer the deprecated spellings"
        );
    }
}

#[test]
fn unattended_help_escalates_and_approves_nothing() {
    let home = tempfile::tempdir().unwrap();
    let out = git_paw(home.path(), home.path(), &["start", "--help"]);
    let help = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    assert!(
        help.contains("escalates every live permission prompt"),
        "{help}"
    );
    assert!(help.contains("it approves nothing"), "{help}");
    assert!(!help.contains("auto-approve"), "{help}");
}
