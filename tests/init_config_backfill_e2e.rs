//! End-to-end integration tests for `init-config-backfill`.
//!
//! Exercises the production binary so the cross-module flow — existing
//! `config.toml` → top-level default-key backfill → session-state worktree
//! enumeration → relocation warning on stderr — is covered behaviourally, not
//! only at the unit level (`migrate_existing_config`,
//! `placement_backfill_warning`).
//!
//! Covers the `core-init` spec scenarios:
//!
//! - "Init backfills a missing top-level default key"
//! - "Backfilling child placement into a repo with existing sibling worktrees
//!   warns"
//! - "Backfilling placement with no existing worktrees does not warn"
//!
//! These tests deliberately do NOT call `setup_test_repo()` (the live-session
//! guard helper): the seeded session name is guaranteed-absent from tmux and
//! `git paw init` never probes or creates a tmux session, so the run is
//! socket-isolated.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Output};

use assert_cmd::Command;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> Output {
    StdCommand::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("git command")
}

/// A repo at `<outer>/proj` whose config omits `worktree_placement`, plus an
/// isolated `HOME` so the binary resolves this fixture's session receipts and
/// global config instead of the developer's.
struct Fixture {
    home: TempDir,
    _outer: TempDir,
    repo: PathBuf,
    config_path: PathBuf,
}

impl Fixture {
    /// Builds a committed git repo with a `.git-paw/config.toml` that omits
    /// `worktree_placement` (so the repo resolves to the sibling layout) but
    /// already carries `[supervisor]`, so the migration has no section to
    /// append and only the key backfill is exercised.
    fn new() -> Self {
        let home = TempDir::new().expect("home");
        let outer = TempDir::new().expect("outer");
        let repo = outer.path().join("proj");
        fs::create_dir_all(&repo).expect("create repo dir");

        git(&repo, &["init", "-q"]);
        git(&repo, &["config", "user.email", "t@e.st"]);
        git(&repo, &["config", "user.name", "Test"]);
        fs::write(repo.join("README.md"), "x").expect("write readme");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "init"]);

        let paw_dir = repo.join(".git-paw");
        fs::create_dir_all(&paw_dir).expect("create .git-paw");
        let config_path = paw_dir.join("config.toml");
        fs::write(&config_path, "[supervisor]\nenabled = false\n").expect("write config");

        Self {
            home,
            _outer: outer,
            repo,
            config_path,
        }
    }

    /// Runs `git paw init` in the fixture repo with the isolated `HOME`.
    fn run_init(&self) -> Output {
        let out = Command::cargo_bin("git-paw")
            .expect("binary exists")
            .current_dir(&self.repo)
            .env("HOME", self.home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .arg("init")
            .output()
            .expect("init runs");
        assert!(
            out.status.success(),
            "init should succeed; stderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    /// Parses the repo config as it stands on disk, returning the raw text too.
    fn parsed_config(&self) -> (String, git_paw::config::PawConfig) {
        let text = fs::read_to_string(&self.config_path).expect("read config");
        let parsed = text
            .parse()
            .unwrap_or_else(|e| panic!("config must parse: {e}\n{text}"));
        (text, parsed)
    }
}

/// Scenario: Init does not widen a profile by stamping the version — a
/// version-1 file with no `[supervisor]` table that writes the approval value
/// `"auto"` stays unversioned, so its `auto` keeps meaning `accept-edits`,
/// and stdout carries one pointer at `git paw config migrate`.
#[test]
fn init_does_not_stamp_a_file_that_writes_a_version1_auto() {
    let fx = Fixture::new();
    fs::write(
        &fx.config_path,
        "[profiles.routine]\nkind = \"worker\"\ndescription = \"Routine\"\n\
         cli = \"claude\"\napproval = \"auto\"\n",
    )
    .expect("write config");

    let out = fx.run_init();
    let stdout = String::from_utf8_lossy(&out.stdout);

    let (after, parsed) = fx.parsed_config();
    assert!(
        !after.lines().any(|l| l.starts_with("version")),
        "init must leave the file unversioned; got:\n{after}"
    );
    let routine = parsed.profiles.values().next().expect("routine profile");
    assert_eq!(
        routine.approval,
        Some(git_paw::config::ApprovalLevel::AcceptEdits),
        "{after}"
    );
    assert_eq!(
        stdout
            .lines()
            .filter(|l| l.contains("git paw config migrate"))
            .count(),
        1,
        "stdout:\n{stdout}"
    );
}
