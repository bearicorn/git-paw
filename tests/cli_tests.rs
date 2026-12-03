//! CLI binary tests.
//!
//! Tests the `git-paw` binary's argument parsing, help output, and version
//! output using `assert_cmd`.

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use tempfile::TempDir;

mod helpers;
use helpers::*;

fn cmd() -> Command {
    Command::cargo_bin("git-paw").expect("binary exists")
}

// ---------------------------------------------------------------------------
// Help output
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Version
// ---------------------------------------------------------------------------

#[test]
fn version_output() {
    cmd()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("git-paw"));
}

// ---------------------------------------------------------------------------
// Default subcommand
// ---------------------------------------------------------------------------

#[test]
fn no_args_behaves_like_start() {
    let tmp = TempDir::new().expect("create temp dir");

    // Both `git-paw` and `git-paw start` should produce the same error
    // when run outside a git repo.
    let no_args = cmd().current_dir(tmp.path()).assert().failure();
    let start = cmd()
        .current_dir(tmp.path())
        .arg("start")
        .env("HOME", tempfile::tempdir().unwrap().path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .assert()
        .failure();

    let no_args_stderr = String::from_utf8_lossy(&no_args.get_output().stderr);
    let start_stderr = String::from_utf8_lossy(&start.get_output().stderr);

    assert_eq!(no_args_stderr, start_stderr);
}

// ---------------------------------------------------------------------------
// Subcommand stubs respond without error
// ---------------------------------------------------------------------------

#[test]
fn stop_runs_without_error() {
    // HOME override: stop reads the user's sessions dir to find a session
    // for the current working directory. Without isolation a CI/dev run
    // could discover (and try to stop!) a real session whose repo_path
    // happens to match. see openspec/changes/test-tmux-isolation
    let home = TempDir::new().expect("home tempdir");
    cmd()
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .arg("stop")
        .assert()
        .success();
}

#[test]
fn status_runs_without_error() {
    let home = TempDir::new().expect("home tempdir");
    cmd()
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .arg("status")
        .assert()
        .success();
}

#[test]
fn list_clis_runs_without_error() {
    let home = TempDir::new().expect("home tempdir");
    cmd()
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .arg("list-clis")
        .assert()
        .success();
}

// ---------------------------------------------------------------------------
// Not-a-repo error
// ---------------------------------------------------------------------------

#[test]
fn start_from_non_git_dir() {
    let tmp = TempDir::new().expect("create temp dir");

    cmd()
        .current_dir(tmp.path())
        .arg("start")
        .env("HOME", tempfile::tempdir().unwrap().path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .assert()
        .failure()
        .stderr(predicate::str::contains("Not a git repository"));
}

// ---------------------------------------------------------------------------
// Invalid usage
// ---------------------------------------------------------------------------

#[test]
fn unknown_subcommand_fails() {
    cmd()
        .arg("nonexistent")
        .assert()
        .failure()
        .stderr(predicate::str::contains("error"));
}

#[test]
fn add_cli_requires_arguments() {
    cmd()
        .arg("add-cli")
        .assert()
        .failure()
        .stderr(predicate::str::contains("required"));
}

#[test]
fn remove_cli_requires_argument() {
    cmd()
        .arg("remove-cli")
        .assert()
        .failure()
        .stderr(predicate::str::contains("required"));
}

// Supervisor CLI tests
//
// These tests exercise the real purge code path. Production reads the session
// file from the XDG data dir (`~/.local/share/git-paw/sessions/<name>.json` on
// Linux, `~/Library/Application Support/git-paw/sessions/<name>.json` on
// macOS) — *not* from `<repo>/.git-paw/`. The earlier versions of these tests
// wrote `<repo>/.git-paw/session.json`, which was never read by `cmd_purge`,
// so they only exercised the missing-session "nothing to do" branch and would
// pass even if the entire purge implementation were deleted.
//
// The fixed tests:
//   * point `HOME` at a temp dir so the binary's XDG data dir lands inside it,
//   * write a real session file with the production filename
//     (`<session_name>.json`) and the production schema (matching
//     `git_paw::session::Session`'s serde representation), and
//   * assert observable side effects (session file removed, `Purged`
//     reported, force flag bypasses prompts).

use std::path::Path;
use std::time::SystemTime;

use git_paw::session::{Session, SessionMode, SessionStatus, WorktreeEntry, save_session_in};

/// XDG data-dir layout used by the binary, mirroring `dirs::data_dir()`.
fn sessions_dir_under_home(home: &Path) -> std::path::PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    }
}

/// Writes a real session JSON via the production serializer to the XDG-style
/// sessions dir under `home`. Returns the resolved sessions dir.
fn write_real_session_for(home: &Path, session: &Session) -> std::path::PathBuf {
    let dir = sessions_dir_under_home(home);
    fs::create_dir_all(&dir).expect("create sessions dir");
    save_session_in(session, &dir).expect("save session");
    dir
}

/// Builds a Session pointing at `repo` with one worktree for `branch`. The
/// worktree is created on disk via real git so production purge can remove
/// it; the worktree path is returned alongside the session.
///
/// The session's `repo_path` is set to the canonical path returned by
/// `git rev-parse --show-toplevel` to match what production
/// `find_session_for_repo` compares against.
fn make_session_with_worktree(
    repo: &Path,
    branch: &str,
    extra_commit: bool,
) -> (Session, std::path::PathBuf) {
    let canonical_repo = git_paw::git::validate_repo(repo).expect("validate repo");
    let wt = git_paw::git::create_worktree(
        &canonical_repo,
        branch,
        false,
        git_paw::config::WorktreePlacement::Sibling,
    )
    .expect("create worktree");
    if extra_commit {
        std::fs::write(wt.path.join("change.txt"), "x").unwrap();
        std::process::Command::new("git")
            .current_dir(&wt.path)
            .args(["add", "."])
            .output()
            .expect("git add");
        std::process::Command::new("git")
            .current_dir(&wt.path)
            .args(["commit", "-q", "-m", "feature work"])
            .output()
            .expect("git commit");
    }
    let session = Session {
        session_name: git_paw::domain::SessionName::from_recorded("paw-cli-purge".to_string()),
        repo_path: canonical_repo,
        project_name: "cli-purge".to_string(),
        created_at: SystemTime::UNIX_EPOCH,
        status: SessionStatus::Active,
        worktrees: vec![WorktreeEntry {
            branch: branch.to_string(),
            worktree_path: git_paw::domain::WorktreePath::new(wt.path.clone()),
            cli: "echo".to_string(),
            profile: None,
            branch_created: wt.branch_created,
            base_branch: None,
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: None,
            cli_session_id: None,
            conversation_started: None,
            spec_id: None,
            ..git_paw::session::test_support::worktree_entry()
        }],
        broker_port: None,
        broker_bind: None,
        broker_log_path: None,
        mode: SessionMode::Bare,
        dashboard_pane: None,
        layout: None,
        broker_authority: None,
        grid: None,
        orchestrator_invocations: Vec::new(),
        ..git_paw::session::test_support::session()
    };
    (session, wt.path)
}

/// `purge --force` with a clean (no unmerged commits) session must succeed,
/// remove the session file, remove the worktree, and not warn about
/// unmerged work.
#[test]
fn test_purge_no_unmerged_runs_without_warning() {
    let tr = setup_test_repo();
    let home = TempDir::new().expect("home tempdir");
    let (session, worktree_path) =
        make_session_with_worktree(tr.path(), "feature/clean-purge", false);
    let sessions_dir = write_real_session_for(home.path(), &session);
    let session_file = sessions_dir.join(format!("{}.json", session.session_name));
    assert!(session_file.exists(), "precondition: session file written");

    let output = cmd()
        .current_dir(tr.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--force"])
        .output()
        .expect("run purge");

    assert!(
        output.status.success(),
        "purge --force should succeed (stderr: {})",
        String::from_utf8_lossy(&output.stderr)
    );

    // Production purge consumed the session file.
    assert!(
        !session_file.exists(),
        "session file should be removed after purge"
    );
    // Stdout reports the actual purge.
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("Purged session '{}'", session.session_name)),
        "stdout should report the purge: {stdout}"
    );
    // No unmerged warning when the worktree has no extra commits.
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("unmerged"),
        "should not warn about unmerged work; stderr: {stderr}"
    );
    // The worktree is gone too.
    assert!(
        !worktree_path.exists(),
        "worktree dir should be removed by purge"
    );
}

/// `purge --force` succeeds and removes the session file; this exercises the
/// non-interactive code path of `cmd_purge` end-to-end.
#[test]
fn test_purge_succeeds_with_force_flag() {
    let tr = setup_test_repo();
    let home = TempDir::new().expect("home tempdir");
    let (session, _wt) = make_session_with_worktree(tr.path(), "feature/force-flag", false);
    let sessions_dir = write_real_session_for(home.path(), &session);
    let session_file = sessions_dir.join(format!("{}.json", session.session_name));
    assert!(session_file.exists(), "precondition: session file written");

    let output = cmd()
        .current_dir(tr.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--force"])
        .output()
        .expect("run purge");

    assert!(
        output.status.success(),
        "purge --force should succeed; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !session_file.exists(),
        "session file should be removed by purge --force"
    );
}

/// With `--force` and unmerged commits, purge still proceeds (no prompt) but
/// must emit the `Warning: ... unmerged commits` notice on stderr.
#[test]
fn test_purge_force_flag_works() {
    let tr = setup_test_repo();
    let home = TempDir::new().expect("home tempdir");
    let (session, _wt) = make_session_with_worktree(tr.path(), "feature/with-unmerged", true);
    let sessions_dir = write_real_session_for(home.path(), &session);
    let session_file = sessions_dir.join(format!("{}.json", session.session_name));

    let output = cmd()
        .current_dir(tr.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["purge", "--force"])
        .output()
        .expect("run purge");

    assert!(
        output.status.success(),
        "purge --force should succeed even with unmerged work; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !session_file.exists(),
        "session file should be removed by purge --force"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Warning:") && stderr.contains("unmerged"),
        "force mode must still emit unmerged warning; stderr: {stderr}"
    );
}

/// Without `--force`, purge prompts on the controlling terminal; the binary
/// is invoked with no tty here, so the dialoguer prompt errors out and the
/// session file is left in place. This verifies that purge does NOT delete
/// state when the user is not given a chance to confirm.
#[test]
fn test_purge_cancel_preserves_worktrees() {
    let tr = setup_test_repo();
    let home = TempDir::new().expect("home tempdir");
    let (session, worktree_path) = make_session_with_worktree(tr.path(), "feature/no-force", false);
    let sessions_dir = write_real_session_for(home.path(), &session);
    let session_file = sessions_dir.join(format!("{}.json", session.session_name));

    let output = cmd()
        .current_dir(tr.path())
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME").env_remove("XDG_CONFIG_HOME")
        .arg("purge") // no --force
        .output()
        .expect("run purge");

    // Without a tty and without --force, the prompt fails, so the binary
    // exits with an error and must NOT touch the session or worktree.
    assert!(
        !output.status.success(),
        "purge without --force in a non-interactive context should not succeed"
    );
    assert!(
        session_file.exists(),
        "session file must survive a cancelled purge"
    );
    assert!(
        worktree_path.exists(),
        "worktree must survive a cancelled purge"
    );
}

// ---------------------------------------------------------------------------
// setup-cli surface (cli-setup: "The setup-cli command applies named setup
// items for one agent CLI", "Help documents every item and option")
// ---------------------------------------------------------------------------

#[test]
fn setup_cli_requires_an_item_flag_or_undo() {
    // clap's usage error exits 2 and names the group's members.
    cmd().args(["setup-cli", "claude"]).assert().code(2).stderr(
        predicate::str::contains("--allowlist")
            .and(predicate::str::contains("--trust"))
            .and(predicate::str::contains("--hooks")),
    );
}

#[test]
fn setup_cli_accepts_undo_without_an_item_flag() {
    // Parsing must succeed; the run then fails for want of a repository or a
    // terminal, which is a different (non-usage) exit.
    let out = cmd()
        .args(["setup-cli", "claude", "--undo", "--dry-run"])
        .current_dir(std::env::temp_dir())
        .assert()
        .get_output()
        .clone();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("required arguments were not provided"),
        "--undo alone must parse: {stderr}"
    );
}

#[test]
fn setup_cli_accepts_an_item_flag_together_with_undo() {
    let out = cmd()
        .args(["setup-cli", "claude", "--undo", "--allowlist", "--dry-run"])
        .current_dir(std::env::temp_dir())
        .assert()
        .get_output()
        .clone();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("required arguments were not provided"),
        "item flags narrow an undo: {stderr}"
    );
}

// ---------------------------------------------------------------------------
// Replay argument parsing (`cli-parsing`, "Replay subcommand")
// ---------------------------------------------------------------------------

mod replay_parsing {
    use clap::Parser;
    use clap::error::ErrorKind;
    use git_paw::cli::{Cli, Command};

    /// The replay fields `(agent, list, session, json, raw)` of `args`.
    fn replay(args: &[&str]) -> (Option<String>, bool, Option<String>, bool, bool) {
        let cli = Cli::try_parse_from(std::iter::once("git-paw").chain(args.iter().copied()))
            .unwrap_or_else(|e| panic!("{args:?} should parse: {e}"));
        match cli.command {
            Some(Command::Replay {
                agent,
                list,
                session,
                json,
                raw,
                cast: _,
            }) => (agent, list, session, json, raw),
            other => panic!("expected Replay, got {other:?}"),
        }
    }

    fn error(args: &[&str]) -> clap::Error {
        Cli::try_parse_from(std::iter::once("git-paw").chain(args.iter().copied()))
            .expect_err("should be rejected")
    }

    #[test]
    fn replay_with_branch() {
        let (agent, list, _, json, raw) = replay(&["replay", "feat/add-auth"]);
        assert_eq!(agent.as_deref(), Some("feat/add-auth"));
        assert!(!list && !json && !raw);
    }

    #[test]
    fn replay_with_no_arguments_and_no_list() {
        let (agent, list, ..) = replay(&["replay"]);
        assert_eq!(agent, None);
        assert!(!list);
    }

    #[test]
    fn replay_with_list() {
        let (agent, list, ..) = replay(&["replay", "--list"]);
        assert!(list);
        assert_eq!(agent, None);
    }

    #[test]
    fn replay_with_session() {
        let (_, _, session, ..) =
            replay(&["replay", "feat/add-auth", "--session", "paw-myproject"]);
        assert_eq!(session.as_deref(), Some("paw-myproject"));
    }

    #[test]
    fn replay_with_json() {
        let (.., json, _) = replay(&["replay", "--json"]);
        assert!(json);
    }

    #[test]
    fn replay_with_raw() {
        let (agent, .., raw) = replay(&["replay", "feat/add-auth", "--raw"]);
        assert!(raw);
        assert_eq!(agent.as_deref(), Some("feat/add-auth"));
    }

    #[test]
    fn raw_without_an_agent_is_rejected() {
        let err = error(&["replay", "--raw"]);
        assert_eq!(err.kind(), ErrorKind::MissingRequiredArgument);
        assert!(err.to_string().contains("<AGENT>"), "{err}");
    }

    #[test]
    fn raw_with_json_is_rejected() {
        assert_eq!(
            error(&["replay", "feat/add-auth", "--raw", "--json"]).kind(),
            ErrorKind::ArgumentConflict
        );
    }

    /// The `cast` field of `args`.
    fn cast(args: &[&str]) -> (Option<String>, bool) {
        let cli = Cli::try_parse_from(std::iter::once("git-paw").chain(args.iter().copied()))
            .unwrap_or_else(|e| panic!("{args:?} should parse: {e}"));
        match cli.command {
            Some(Command::Replay { agent, cast, .. }) => (agent, cast),
            other => panic!("expected Replay, got {other:?}"),
        }
    }

    #[test]
    fn replay_with_cast() {
        let (agent, cast) = cast(&["replay", "feat/add-auth", "--cast"]);
        assert!(cast);
        assert_eq!(agent.as_deref(), Some("feat/add-auth"));
    }

    #[test]
    fn cast_without_an_agent_is_rejected() {
        let err = error(&["replay", "--cast"]);
        assert_eq!(err.kind(), ErrorKind::MissingRequiredArgument);
        assert!(err.to_string().contains("<AGENT>"), "{err}");
    }

    #[test]
    fn cast_conflicts_with_raw_json_and_list() {
        for flag in ["--raw", "--json", "--list"] {
            assert_eq!(
                error(&["replay", "feat/add-auth", "--cast", flag]).kind(),
                ErrorKind::ArgumentConflict,
                "{flag}"
            );
        }
    }

    #[test]
    fn help_describes_cast() {
        let help = error(&["replay", "--help"]).to_string();
        for anchor in ["--cast", "asciinema", "git paw replay feat/add-auth --cast"] {
            assert!(help.contains(anchor), "{anchor:?}: {help}");
        }
    }

    #[test]
    fn replay_with_color() {
        assert_eq!(
            error(&["replay", "feat/add-auth", "--color"]).kind(),
            ErrorKind::UnknownArgument
        );
    }

    #[test]
    fn replay_help_text() {
        let err = error(&["replay", "--help"]);
        assert_eq!(err.kind(), ErrorKind::DisplayHelp);
        let help = err.to_string();
        for anchor in [
            "[AGENT]",
            "--list",
            "--session",
            "--json",
            "--raw",
            "unmodified",
            "Examples:",
            "git paw replay feat/add-auth --raw | less -R",
        ] {
            assert!(help.contains(anchor), "help lacks {anchor:?}:\n{help}");
        }
    }
}
