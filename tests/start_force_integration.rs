//! Integration tests for the uncommitted-spec guard of
//! `git paw start --from-specs` and its `--force` override.
//!
//! A launch from specs that are untracked or modified is refused with exit 2
//! before anything is created, on the bare and the coordinated path. With
//! `--force` it launches and says once that it ignored them. Each spec is
//! checked where its format keeps it.

use std::fs;
use std::path::Path;
use std::process::Command as StdCommand;

use assert_cmd::Command;
use git_paw::config::{PawConfig, SpecsConfig};
use git_paw::git::check_uncommitted_specs;
use git_paw::specs::{locate_specs, scan_specs};
use tempfile::TempDir;

mod helpers;
use helpers::*;

/// The not-attempted exit code.
const NOT_ATTEMPTED: i32 = 2;

const FORCE_LINE: &str = "ignored because of --force";

/// An isolated `git-paw` invocation: its own home, data dir and tmux socket.
struct Env {
    home: TempDir,
    data: TempDir,
    tmux: TmuxTestEnv,
}

impl Env {
    fn new() -> Self {
        Self {
            home: TempDir::new().expect("home tempdir"),
            data: TempDir::new().expect("data tempdir"),
            tmux: tmux_test_env(),
        }
    }

    fn run(&self, repo: &Path, args: &[&str]) -> std::process::Output {
        let mut cmd = Command::cargo_bin("git-paw").expect("binary exists");
        self.tmux.apply_assert(&mut cmd);
        cmd.current_dir(repo)
            .env("HOME", self.home.path())
            .env("XDG_DATA_HOME", self.data.path())
            .env_remove("XDG_CONFIG_HOME")
            .args(args)
            .output()
            .expect("run git-paw")
    }

    /// Asserts the refused launch left no worktree, session file or tmux
    /// server behind.
    fn assert_nothing_created(&self, tr: &TestRepo) {
        let siblings: Vec<_> = fs::read_dir(tr.path().parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(siblings, ["repo"], "no sibling worktree may be created");
        assert!(
            !tr.path().join(".git-paw").join("worktrees").exists(),
            "no child worktree may be created"
        );
        let worktrees = git(tr.path(), &["worktree", "list", "--porcelain"]);
        assert_eq!(
            worktrees.matches("worktree ").count(),
            1,
            "git registers only the main worktree: {worktrees}"
        );
        assert!(
            !self.data.path().join("git-paw").join("sessions").exists(),
            "no session file may be written"
        );
        let sockets: Vec<_> = fs::read_dir(self.tmux.socket_dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("tmux-"))
            .collect();
        assert!(sockets.is_empty(), "no tmux server may start: {sockets:?}");
    }
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = StdCommand::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn commit_all(repo: &Path) {
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "specs"]);
}

/// Writes `.git-paw/config.toml` with the given `[specs]` table and an `echo`
/// CLI so detection succeeds, then commits it so only the specs are dirty.
fn write_config(repo: &Path, specs: &str) {
    let paw_dir = repo.join(".git-paw");
    fs::create_dir_all(&paw_dir).expect("create .git-paw");
    let config = format!(
        "default_cli = \"echo\"\n\n{specs}\n\n[clis.echo]\ncommand = \"echo\"\ndisplay_name = \"Echo\"\n"
    );
    fs::write(paw_dir.join("config.toml"), config).expect("write config");
    commit_all(repo);
}

const OPENSPEC: &str = "[specs]\ntype = \"openspec\"\ndir = \"openspec/changes\"";
const MARKDOWN: &str = "[specs]\ntype = \"markdown\"\ndir = \"specs\"";

/// Writes a pending `OpenSpec` change at `openspec/changes/<id>/`.
fn write_openspec_change(repo: &Path, id: &str) {
    let dir = repo.join("openspec").join("changes").join(id);
    fs::create_dir_all(&dir).expect("create change dir");
    fs::write(dir.join("proposal.md"), format!("# {id}\n")).unwrap();
    fs::write(dir.join("tasks.md"), "- [ ] 1.1 Implement the feature\n").unwrap();
}

/// A repository whose `OpenSpec` change `my-change` is untracked.
fn repo_with_untracked_change() -> TestRepo {
    let tr = setup_test_repo();
    write_config(tr.path(), OPENSPEC);
    write_openspec_change(tr.path(), "my-change");
    tr
}

fn stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn untracked_openspec_change_refuses_the_bare_launch() {
    let tr = repo_with_untracked_change();
    let env = Env::new();

    let out = env.run(
        tr.path(),
        &["start", "--bare", "--from-specs", "--cli", "echo"],
    );

    assert_eq!(out.status.code(), Some(NOT_ATTEMPTED), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("my-change"), "names the spec: {err}");
    assert!(err.contains("--force"), "names the flag: {err}");
    assert!(
        err.contains("would not see them"),
        "says why it refuses: {err}"
    );
    env.assert_nothing_created(&tr);
}

#[test]
fn untracked_openspec_change_refuses_the_coordinated_launch() {
    let tr = repo_with_untracked_change();
    let env = Env::new();

    let out = env.run(
        tr.path(),
        &["start", "--coordinated", "--from-specs", "--cli", "echo"],
    );

    assert_eq!(out.status.code(), Some(NOT_ATTEMPTED), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("my-change"), "names the spec: {err}");
    assert!(err.contains("--force"), "names the flag: {err}");
    env.assert_nothing_created(&tr);
}

#[test]
fn modified_markdown_spec_refuses_the_launch() {
    let tr = setup_test_repo();
    write_config(tr.path(), MARKDOWN);
    let specs = tr.path().join("specs");
    fs::create_dir_all(&specs).unwrap();
    fs::write(
        specs.join("md-spec.md"),
        "---\npaw_status: pending\n---\nDo it.\n",
    )
    .unwrap();
    commit_all(tr.path());
    fs::write(
        specs.join("md-spec.md"),
        "---\npaw_status: pending\n---\nDo it differently.\n",
    )
    .unwrap();
    let env = Env::new();

    let out = env.run(
        tr.path(),
        &["start", "--bare", "--from-specs", "--cli", "echo"],
    );

    assert_eq!(out.status.code(), Some(NOT_ATTEMPTED), "{}", stderr(&out));
    assert!(stderr(&out).contains("md-spec"), "{}", stderr(&out));
    env.assert_nothing_created(&tr);
}

#[test]
fn committed_specs_launch_without_any_uncommitted_message() {
    let tr = repo_with_untracked_change();
    commit_all(tr.path());
    let env = Env::new();

    let out = env.run(
        tr.path(),
        &[
            "start",
            "--bare",
            "--from-specs",
            "--cli",
            "echo",
            "--dry-run",
        ],
    );

    assert!(out.status.success(), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(
        !err.contains("uncommitted"),
        "no uncommitted-spec message: {err}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("my-change"), "plans the spec: {stdout}");
}

#[test]
fn force_launches_and_says_once_that_it_ignored_the_specs() {
    let tr = repo_with_untracked_change();
    let env = Env::new();

    let out = env.run(
        tr.path(),
        &[
            "start",
            "--bare",
            "--from-specs",
            "--cli",
            "echo",
            "--dry-run",
            "--force",
        ],
    );

    assert!(out.status.success(), "{}", stderr(&out));
    let err = stderr(&out);
    assert_eq!(
        err.matches(FORCE_LINE).count(),
        1,
        "one --force line: {err}"
    );
    assert!(err.contains("my-change"), "the line names the spec: {err}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Dry run \u{2014} session plan"),
        "the launch proceeds: {stdout}"
    );
}

/// The ids the check reports for the specs `config` scans in `repo`.
fn dirty_spec_ids(repo: &Path, config: &PawConfig, dir: &str) -> Vec<String> {
    let entries = scan_specs(config, repo).expect("scan specs");
    let locations = locate_specs(&repo.join(dir), &entries);
    check_uncommitted_specs(repo, &entries, &locations).expect("check specs")
}

#[test]
fn openspec_change_is_checked_without_any_specs_dir_entry() {
    let tr = setup_test_repo();
    write_openspec_change(tr.path(), "add-x");
    commit_all(tr.path());
    fs::write(
        tr.path().join("openspec/changes/add-x/tasks.md"),
        "- [ ] 1.1 Implement it differently\n",
    )
    .unwrap();
    assert!(!tr.path().join("specs").join("add-x").exists());
    let config = PawConfig {
        specs: Some(SpecsConfig {
            wave: None,
            dir: Some("openspec/changes".to_string()),
            spec_type: Some("openspec".to_string()),
        }),
        ..Default::default()
    };

    assert_eq!(
        dirty_spec_ids(tr.path(), &config, "openspec/changes"),
        ["add-x"]
    );
}

#[test]
fn speckit_feature_is_checked_in_its_feature_directory() {
    let tr = setup_test_repo();
    let feature = tr.path().join("specs").join("001-alpha");
    fs::create_dir_all(&feature).unwrap();
    fs::write(feature.join("spec.md"), "Alpha.\n").unwrap();
    commit_all(tr.path());
    fs::write(
        feature.join("tasks.md"),
        "## Phase 1: Setup\n- [ ] T001 Scaffold\n",
    )
    .unwrap();
    let config = PawConfig {
        specs: Some(SpecsConfig {
            wave: None,
            dir: Some("specs".to_string()),
            spec_type: Some("speckit".to_string()),
        }),
        ..Default::default()
    };

    let dirty = dirty_spec_ids(tr.path(), &config, "specs");

    assert!(
        !dirty.is_empty(),
        "the feature's untracked tasks.md is reported"
    );
    let entries = scan_specs(&config, tr.path()).unwrap();
    assert_eq!(
        dirty,
        entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
        "every entry of the feature is reported"
    );
}

#[test]
fn dry_run_previews_uncommitted_specs_with_a_warning() {
    let tr = repo_with_untracked_change();
    let env = Env::new();

    let out = env.run(
        tr.path(),
        &[
            "start",
            "--bare",
            "--from-specs",
            "--cli",
            "echo",
            "--dry-run",
        ],
    );

    assert!(out.status.success(), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(
        err.contains("my-change") && err.contains("a launch would refuse them without --force"),
        "the preview warns: {err}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Dry run \u{2014} session plan"),
        "the preview is shown: {stdout}"
    );
}

#[test]
fn force_launches_a_real_session_from_uncommitted_specs() {
    let tr = repo_with_untracked_change();
    let env = Env::new();

    let out = env.run(
        tr.path(),
        &[
            "start",
            "--bare",
            "--from-specs",
            "--cli",
            "echo",
            "--force",
        ],
    );
    let worktrees = git(tr.path(), &["worktree", "list", "--porcelain"]);
    let _ = env.run(tr.path(), &["purge", "--force"]);

    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stderr(&out).matches(FORCE_LINE).count(),
        1,
        "{}",
        stderr(&out)
    );
    assert_eq!(
        worktrees.matches("worktree ").count(),
        2,
        "the spec's worktree was created: {worktrees}"
    );
}

#[test]
fn a_spec_outside_the_repository_is_not_checked() {
    let tr = setup_test_repo();
    let shared = tr.path().parent().unwrap().join("shared-specs");
    fs::create_dir_all(&shared).unwrap();
    fs::write(
        shared.join("outside.md"),
        "---\npaw_status: pending\n---\nDo it.\n",
    )
    .unwrap();
    let config = PawConfig {
        specs: Some(SpecsConfig {
            wave: None,
            dir: Some("../shared-specs".to_string()),
            spec_type: Some("markdown".to_string()),
        }),
        ..Default::default()
    };

    assert_eq!(
        scan_specs(&config, tr.path()).expect("scan").len(),
        1,
        "the outside spec is discovered"
    );
    assert!(dirty_spec_ids(tr.path(), &config, "../shared-specs").is_empty());
}
