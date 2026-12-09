//! `git paw finish` run in-process against temporary repositories, with the
//! fake terminal backend for the agents' surfaces and, where a test needs
//! one, an in-process broker.
//!
//! The session is passed in instead of read from the session store, so no
//! test reads or writes anything under `HOME`. For the same reason no branch
//! the session records is ever torn down here: teardown rewrites the store.
//! The tear-down paths are covered by `tests/finish_e2e.rs`.
//!
//! Tests that pass `--rebase` are `#[serial]`: the rebase in flight is one
//! record per process.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use serial_test::serial;
use tempfile::TempDir;

use super::*;
use crate::broker::messages::StatusPayload;
use crate::broker::{BrokerHandle, BrokerState, start_broker};
use crate::commands::CaptureOutput;
use crate::config::{BrokerConfig, FinishConfig, PawConfig, SupervisorConfig};
use crate::domain::{SessionName, WorktreePath};
use crate::session::{PaneLayout, test_support};
use crate::terminal::SessionLiveness;
use crate::terminal::fake::FakeBackend;

const SESSION: &str = "paw-finish-run-test";

/// The session's broker credential when it records a broker.
const AUTHORITY: &str = "queue-cred";

/// A screen the `claude` profile reads as mid-response.
const MID_RESPONSE: &str = "Thinking (esc to interrupt)";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str, content: &str) -> String {
    let path = dir.join(file);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(&path, content).expect("write");
    git(dir, &["add", "-f", file]);
    git(dir, &["commit", "-q", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A repository on `main` with one commit of `README.md`, its worktrees
/// beside it in the same temporary folder.
struct Repo {
    _dir: TempDir,
    root: PathBuf,
}

impl Repo {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let root = fs::canonicalize(dir.path())
            .expect("canonical")
            .join("repo");
        fs::create_dir_all(&root).expect("mkdir");
        git(&root, &["init", "-q", "-b", "main"]);
        let hooks = root.join(".git/hooks");
        for (key, value) in [
            ("user.email", "t@example.com"),
            ("user.name", "t"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", &hooks.to_string_lossy()),
        ] {
            git(&root, &["config", key, value]);
        }
        commit(&root, "README.md", "# repo\n");
        Self { _dir: dir, root }
    }

    fn tip(&self, rev: &str) -> String {
        git(&self.root, &["rev-parse", rev])
    }

    /// A worktree for a new `branch` cut from `from`, with one commit of
    /// `<slug>.txt` on it.
    fn agent(&self, branch: &str, from: &str) -> PathBuf {
        let slug = branch.replace('/', "-");
        let path = self
            .root
            .parent()
            .expect("sandbox")
            .join(format!("wt-{slug}"));
        git(
            &self.root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                &path.to_string_lossy(),
                from,
            ],
        );
        commit(&path, &format!("{slug}.txt"), &format!("{branch}\n"));
        path
    }

    fn hook(&self, name: &str, body: &str) {
        let path = self.root.join(".git/hooks").join(name);
        fs::create_dir_all(path.parent().expect("hooks")).expect("mkdir");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write hook");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    /// Every ref and worktree, to prove a refused run changed nothing.
    fn snapshot(&self) -> (String, String) {
        (
            git(
                &self.root,
                &["for-each-ref", "--format=%(refname) %(objectname)"],
            ),
            git(&self.root, &["worktree", "list", "--porcelain"]),
        )
    }

    /// Runs `git paw finish` with `existing` as the repository's session.
    fn finish(
        &self,
        config: PawConfig,
        backend: &FakeBackend,
        existing: Option<Session>,
        opts: FinishOptions,
        out: &mut CaptureOutput,
    ) -> Result<FinishOutcome, PawError> {
        let ctx = CommandContext::with_config(self.root.clone(), config);
        finish_for(
            &ctx,
            opts,
            backend,
            &move |_: &Path| Ok(existing.clone()),
            out,
        )
    }
}

fn branches(names: &[&str]) -> FinishOptions {
    FinishOptions {
        branches: names.iter().map(|b| (*b).to_string()).collect(),
        ..FinishOptions::default()
    }
}

fn rebase(names: &[&str]) -> FinishOptions {
    FinishOptions {
        rebase: true,
        ..branches(names)
    }
}

fn with_test_command(command: &str) -> PawConfig {
    PawConfig {
        supervisor: Some(SupervisorConfig {
            test_command: Some(command.to_string()),
            ..SupervisorConfig::default()
        }),
        ..PawConfig::default()
    }
}

/// An active session recording `agents` (branch, worktree) as `claude`
/// agents, with a broker on `broker_port` when given.
fn session(repo: &Repo, agents: &[(&str, &Path)], broker_port: Option<u16>) -> Session {
    Session {
        session_name: SessionName::from_recorded(SESSION.to_string()),
        repo_path: repo.root.clone(),
        layout: Some(PaneLayout::Grid),
        broker_port,
        broker_bind: broker_port.map(|_| "127.0.0.1".to_string()),
        broker_authority: broker_port.map(|_| AUTHORITY.to_string()),
        worktrees: agents
            .iter()
            .map(|(branch, path)| WorktreeEntry {
                branch: (*branch).to_string(),
                worktree_path: WorktreePath::new(path.to_path_buf()),
                cli: "claude".to_string(),
                branch_created: true,
                base_branch: Some("main".to_string()),
                ..test_support::worktree_entry()
            })
            .collect(),
        ..test_support::session()
    }
}

/// A running session with one idle surface per worktree in `live`.
fn live(worktrees: &[&Path]) -> FakeBackend {
    let backend = FakeBackend::new();
    backend.script_session(SESSION, true, SessionLiveness::Alive);
    for (i, path) in worktrees.iter().enumerate() {
        backend.add_surface(SESSION, i + 1, Some(path));
    }
    backend
}

fn document(out: &CaptureOutput) -> Value {
    serde_json::from_str(&out.lines.join("\n"))
        .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}): {:?}", out.lines))
}

fn outcomes(doc: &Value) -> Vec<(String, String)> {
    doc["branches"]
        .as_array()
        .expect("branches")
        .iter()
        .map(|b| {
            (
                b["branch"].as_str().expect("branch").to_string(),
                b["outcome"].as_str().expect("outcome").to_string(),
            )
        })
        .collect()
}

/// The queue line for `branch`, or an empty string.
fn line_for(out: &CaptureOutput, branch: &str) -> String {
    out.lines
        .iter()
        .find(|l| l.starts_with(&format!("{branch}:")))
        .cloned()
        .unwrap_or_default()
}

fn assert_restored(repo: &Repo, branch: &str, worktree: &Path, tip: &str) {
    assert_eq!(repo.tip(branch), tip, "back at the pre-rebase tip");
    assert_eq!(git(worktree, &["branch", "--show-current"]), branch);
    assert_eq!(git(worktree, &["status", "--porcelain"]), "");
    let git_dir = PathBuf::from(git(worktree, &["rev-parse", "--absolute-git-dir"]));
    assert!(
        !git_dir.join("rebase-merge").exists() && !git_dir.join("rebase-apply").exists(),
        "no rebase in progress"
    );
}

fn spawn_broker() -> (BrokerHandle, String, u16) {
    let mut attempts = 0;
    loop {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("bind ephemeral port")
            .local_addr()
            .expect("local addr")
            .port();
        let config = BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: "127.0.0.1".to_string(),
            ..BrokerConfig::default()
        };
        let state = BrokerState::new(None).with_authority(Some(AUTHORITY.to_string()));
        match start_broker(&config, state, Vec::new()) {
            Ok(handle) => return (handle, format!("http://127.0.0.1:{port}"), port),
            Err(_) if attempts < 10 => attempts += 1,
            Err(e) => panic!("failed to start test broker: {e}"),
        }
    }
}

/// Every message in the broker log.
fn broker_log(url: &str) -> Vec<BrokerMessage> {
    BrokerClient::new(url.to_string())
        .log_page(0, None)
        .expect("read broker log")
        .entries
        .into_iter()
        .map(|e| e.message)
        .collect()
}

/// Every `agent.feedback` in the broker log, as (target agent, errors).
fn feedback(url: &str) -> Vec<(String, Vec<String>)> {
    broker_log(url)
        .into_iter()
        .filter_map(|m| match m {
            BrokerMessage::Feedback { agent_id, payload } => Some((agent_id, payload.errors)),
            _ => None,
        })
        .collect()
}

// --- single-branch finish ----------------------------------------------------

/// "Finish refuses to run inside a linked worktree".
#[test]
fn finish_from_inside_a_linked_worktree_changes_nothing() {
    let repo = Repo::new();
    let wt = repo.agent("feat/x", "main");
    let existing = session(&repo, &[("feat/x", &wt)], None);
    let backend = FakeBackend::new();
    let before = repo.snapshot();
    let ctx = CommandContext::with_config(wt.clone(), PawConfig::default());

    let err = finish_for(
        &ctx,
        branches(&["feat/x"]),
        &backend,
        &move |_: &Path| Ok(Some(existing.clone())),
        &mut CaptureOutput::default(),
    )
    .expect_err("refused");

    assert_eq!(err.exit_code(), 1);
    assert!(
        err.to_string().contains(&repo.root.display().to_string()),
        "names the main working tree: {err}"
    );
    assert_eq!(repo.snapshot(), before);
    assert!(backend.operations().is_empty());
}

/// "Only git-paw-managed files is clean".
#[test]
fn a_worktree_dirty_only_with_managed_files_is_clean() {
    let repo = Repo::new();
    let wt = repo.agent("feat/x", "main");
    fs::create_dir_all(wt.join(".git-paw")).expect("mkdir");
    fs::write(wt.join(".git-paw/AGENTS.local.md"), "sidecar\n").expect("write");
    let tip = repo.tip("feat/x");

    repo.finish(
        PawConfig::default(),
        &FakeBackend::new(),
        None,
        branches(&["feat/x"]),
        &mut CaptureOutput::default(),
    )
    .expect("finish");

    assert_eq!(repo.tip("main"), tip);
}

/// "Default target is the default branch" in a `master` repository.
#[test]
fn the_default_target_is_the_resolved_default_branch() {
    let repo = Repo::new();
    git(&repo.root, &["branch", "-m", "main", "master"]);
    git(&repo.root, &["checkout", "-q", "-b", "feat/x"]);
    let tip = commit(&repo.root, "x.txt", "x\n");
    git(&repo.root, &["checkout", "-q", "master"]);

    let outcome = repo
        .finish(
            PawConfig::default(),
            &FakeBackend::new(),
            None,
            branches(&["feat/x"]),
            &mut CaptureOutput::default(),
        )
        .expect("finish");

    assert_eq!(outcome.target, "master");
    assert_eq!(repo.tip("master"), tip);
}

/// "Missing target is created at the branch tip" (the created branch's
/// deletion is checked end to end, since it tears the agent down).
#[test]
fn a_missing_target_is_created_at_the_branch_tip() {
    let repo = Repo::new();
    repo.agent("feat/x", "main");
    let (tip, main) = (repo.tip("feat/x"), repo.tip("main"));

    let outcome = repo
        .finish(
            PawConfig::default(),
            &FakeBackend::new(),
            None,
            FinishOptions {
                into: Some("pr/export".to_string()),
                ..branches(&["feat/x"])
            },
            &mut CaptureOutput::default(),
        )
        .expect("finish");

    assert!(outcome.target_created);
    assert_eq!(repo.tip("pr/export"), tip);
    assert_eq!(repo.tip("main"), main, "the default branch is untouched");
}

fn merge_commit_config() -> PawConfig {
    PawConfig {
        finish: Some(FinishConfig {
            strategy: Some(FinishStrategy::MergeCommit),
        }),
        ..PawConfig::default()
    }
}

/// "Config selects merge commits".
#[test]
fn the_merge_commit_strategy_creates_a_merge_with_both_parents() {
    let repo = Repo::new();
    repo.agent("feat/x", "main");
    let main_before = commit(&repo.root, "main.txt", "main\n");
    let tip = repo.tip("feat/x");

    repo.finish(
        merge_commit_config(),
        &FakeBackend::new(),
        None,
        branches(&["feat/x"]),
        &mut CaptureOutput::default(),
    )
    .expect("finish");

    let parents = git(&repo.root, &["rev-list", "--parents", "-n", "1", "main"]);
    let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
    assert_eq!(parents, vec![main_before.as_str(), tip.as_str()]);
}

/// "Flag overrides config".
#[test]
fn ff_only_overrides_the_configured_merge_commit_strategy() {
    let repo = Repo::new();
    repo.agent("feat/x", "main");
    commit(&repo.root, "main.txt", "main\n");
    let before = repo.snapshot();

    let err = repo
        .finish(
            merge_commit_config(),
            &FakeBackend::new(),
            None,
            FinishOptions {
                strategy: Some(FinishStrategy::FfOnly),
                ..branches(&["feat/x"])
            },
            &mut CaptureOutput::default(),
        )
        .expect_err("refused");

    assert_eq!(err.exit_code(), 3, "{err}");
    assert_eq!(repo.snapshot(), before);
}

/// "Target checked out at the root with a dirty checkout".
#[test]
fn a_dirty_root_checkout_of_the_target_is_refused_naming_it() {
    let repo = Repo::new();
    repo.agent("feat/x", "main");
    fs::write(repo.root.join("README.md"), "edited\n").expect("write");
    let before = repo.snapshot();

    let err = repo
        .finish(
            PawConfig::default(),
            &FakeBackend::new(),
            None,
            branches(&["feat/x"]),
            &mut CaptureOutput::default(),
        )
        .expect_err("refused");

    assert_eq!(err.exit_code(), 1);
    let message = err.to_string();
    assert!(
        message.contains(&repo.root.display().to_string()),
        "{message}"
    );
    assert!(message.contains("README.md"), "{message}");
    assert_eq!(repo.snapshot(), before);
}

/// "Target not checked out moves by compare-and-swap".
#[test]
fn a_target_checked_out_nowhere_moves_without_switching_any_checkout() {
    let repo = Repo::new();
    git(&repo.root, &["branch", "release", "main"]);
    repo.agent("feat/x", "main");
    let (tip, main) = (repo.tip("feat/x"), repo.tip("main"));

    repo.finish(
        PawConfig::default(),
        &FakeBackend::new(),
        None,
        FinishOptions {
            into: Some("release".to_string()),
            ..branches(&["feat/x"])
        },
        &mut CaptureOutput::default(),
    )
    .expect("finish");

    assert_eq!(repo.tip("release"), tip);
    assert_eq!(git(&repo.root, &["branch", "--show-current"]), "main");
    assert_eq!(repo.tip("main"), main);
}

/// "Unmanaged worktree is left in place".
#[test]
fn an_unmanaged_worktree_is_integrated_and_left_in_place() {
    let repo = Repo::new();
    let wt = repo.agent("feat/y", "main");
    let tip = repo.tip("feat/y");
    let mut out = CaptureOutput::default();

    let outcome = repo
        .finish(
            PawConfig::default(),
            &FakeBackend::new(),
            None,
            branches(&["feat/y"]),
            &mut out,
        )
        .expect("finish");

    assert_eq!(repo.tip("main"), tip);
    assert!(wt.exists());
    assert_eq!(
        outcome.branches[0].worktree_left.as_deref(),
        Some(wt.as_path())
    );
    assert!(
        out.warnings.iter().any(|w| w.contains("left in place")),
        "{:?}",
        out.warnings
    );
}

/// "A refused integration prints the document and exits 3".
#[test]
fn finish_json_prints_a_refusal_and_exits_3() {
    let repo = Repo::new();
    repo.agent("feat/x", "main");
    commit(&repo.root, "main.txt", "main\n");
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            PawConfig::default(),
            &FakeBackend::new(),
            None,
            FinishOptions {
                json: true,
                ..branches(&["feat/x"])
            },
            &mut out,
        )
        .expect_err("refused");

    assert_eq!(err.exit_code(), 3);
    let b = &document(&out)["branches"][0];
    assert_eq!(b["outcome"], "refused");
    assert!(b["reason"].is_string());
}

/// "A failed finish prints nothing on stdout".
#[test]
fn finish_json_with_a_dirty_worktree_leaves_stdout_empty() {
    let repo = Repo::new();
    let wt = repo.agent("feat/x", "main");
    fs::write(wt.join("dirty.txt"), "dirty\n").expect("write");
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            PawConfig::default(),
            &FakeBackend::new(),
            None,
            FinishOptions {
                json: true,
                ..branches(&["feat/x"])
            },
            &mut out,
        )
        .expect_err("refused");

    assert_eq!(err.exit_code(), 1);
    assert!(out.lines.is_empty(), "stdout: {:?}", out.lines);
    assert!(err.to_string().contains("dirty.txt"), "{err}");
}

/// "Live broker receives advanced-main". `feat/x` is not recorded in the
/// session, so nothing is torn down.
#[test]
fn a_live_broker_receives_one_advanced_main() {
    let repo = Repo::new();
    let (_broker, url, port) = spawn_broker();
    repo.agent("feat/x", "main");
    let tip = repo.tip("feat/x");
    let mut out = CaptureOutput::default();

    repo.finish(
        PawConfig::default(),
        &FakeBackend::new(),
        Some(session(&repo, &[], Some(port))),
        FinishOptions {
            json: true,
            ..branches(&["feat/x"])
        },
        &mut out,
    )
    .expect("finish");

    assert_eq!(document(&out)["broker_notified"], true);
    let advanced: Vec<_> = broker_log(&url)
        .into_iter()
        .filter_map(|m| match m {
            BrokerMessage::AdvancedMain { payload } => Some(payload),
            _ => None,
        })
        .collect();
    assert_eq!(advanced.len(), 1, "exactly one advanced-main");
    assert_eq!(advanced[0].merged_branch, "feat/x");
    assert_eq!(advanced[0].base, "main");
    assert_eq!(advanced[0].new_main_sha, tip[..12]);
}

/// "No broker does not fail finish".
#[test]
fn no_broker_is_one_warning_and_exit_0() {
    let repo = Repo::new();
    repo.agent("feat/x", "main");
    let mut out = CaptureOutput::default();

    repo.finish(
        PawConfig::default(),
        &FakeBackend::new(),
        None,
        branches(&["feat/x"]),
        &mut out,
    )
    .expect("finish");

    let warnings: Vec<&String> = out
        .warnings
        .iter()
        .filter(|w| w.contains("broker"))
        .collect();
    assert_eq!(warnings.len(), 1, "{:?}", out.warnings);
}

/// Work the agent wrote after the precondition check — here by a
/// `post-merge` hook that runs while the default branch is integrated — is
/// never removed: the worktree and its session entry are kept and reported.
#[test]
fn work_written_after_the_check_keeps_the_worktree_and_session_entry() {
    let repo = Repo::new();
    let wt = repo.agent("feat/x", "main");
    let existing = Session {
        status: crate::session::SessionStatus::Stopped,
        ..session(&repo, &[("feat/x", &wt)], None)
    };
    repo.hook(
        "post-merge",
        &format!("echo late > '{}/late.txt'", wt.display()),
    );
    let tip = repo.tip("feat/x");
    let mut out = CaptureOutput::default();

    let outcome = repo
        .finish(
            PawConfig::default(),
            &FakeBackend::new(),
            Some(existing),
            FinishOptions {
                json: true,
                ..branches(&["feat/x"])
            },
            &mut out,
        )
        .expect("finish");

    assert_eq!(repo.tip("main"), tip, "the integration itself stands");
    assert!(wt.join("late.txt").exists(), "the late work is kept");
    assert_eq!(
        outcome.branches[0].worktree_left.as_deref(),
        Some(wt.as_path())
    );
    assert!(git(&repo.root, &["branch", "--list", "feat/x"]).contains("feat/x"));
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("late.txt") && w.contains("session entry")),
        "{:?}",
        out.warnings
    );
    let b = &document(&out)["branches"][0];
    assert_eq!(b["worktree_removed"], false);
    assert_eq!(b["branch_deleted"], false);
}

// --- the queue ---------------------------------------------------------------

/// "Verified selection": only verified agents, in session order.
#[test]
fn verified_selects_only_verified_agents_in_session_order() {
    let (_broker, url, port) = spawn_broker();
    let repo = Repo::new();
    let existing = session(
        &repo,
        &[
            ("feat/a", Path::new("/wt-a")),
            ("feat/b", Path::new("/wt-b")),
            ("feat/c", Path::new("/wt-c")),
        ],
        Some(port),
    );
    let client = BrokerClient::new(url);
    let status = |id: &str, status: &str| BrokerMessage::Status {
        agent_id: id.to_string(),
        payload: StatusPayload {
            status: status.to_string(),
            modified_files: Vec::new(),
            message: None,
            cli: None,
            phase: None,
            detail: None,
            activity: None,
        },
    };
    // A `verified` status is a verdict: it carries the session credential.
    for id in ["feat-c", "feat-a"] {
        client
            .publish_with_authority(&status(id, "verified"), Some(AUTHORITY))
            .expect("verify");
    }
    client
        .publish(&status("feat-b", "working"))
        .expect("status");

    assert_eq!(
        verified_branches(Some(&existing)).expect("selection"),
        vec!["feat/a", "feat/c"]
    );
}

/// "Verified selection needs a broker".
#[test]
fn verified_without_a_broker_exits_non_zero_and_changes_nothing() {
    let repo = Repo::new();
    let wt = repo.agent("feat/a", "main");
    let before = repo.snapshot();
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            PawConfig::default(),
            &FakeBackend::new(),
            Some(session(&repo, &[("feat/a", &wt)], None)),
            FinishOptions {
                verified: true,
                ..FinishOptions::default()
            },
            &mut out,
        )
        .expect_err("refused");

    assert_eq!(err.exit_code(), 1);
    assert!(err.to_string().contains("broker"), "{err}");
    assert!(out.lines.is_empty(), "{:?}", out.lines);
    assert_eq!(repo.snapshot(), before);
}

/// "Disjoint branch is rebased and integrated" (neither branch is recorded
/// in the session, so both worktrees stay).
#[test]
#[serial]
fn a_disjoint_branch_is_rebased_retested_and_integrated() {
    let repo = Repo::new();
    repo.agent("feat/a", "main");
    repo.agent("feat/b", "main");
    let tip_a = repo.tip("feat/a");
    let mut out = CaptureOutput::default();

    repo.finish(
        with_test_command("test -f feat-b.txt"),
        &FakeBackend::new(),
        None,
        rebase(&["feat/a", "feat/b"]),
        &mut out,
    )
    .expect("finish");

    assert_eq!(line_for(&out, "feat/b"), "feat/b: integrated after rebase");
    let main = repo.tip("main");
    assert_eq!(repo.tip("main~1"), tip_a);
    let parents = git(&repo.root, &["rev-list", "--parents", "-n", "1", &main]);
    assert_eq!(parents.split_whitespace().count(), 2, "no merge commit");
    assert!(repo.root.join("feat-a.txt").exists() && repo.root.join("feat-b.txt").exists());
}

/// "Busy agent is skipped".
#[test]
#[serial]
fn a_busy_agent_is_skipped_with_its_worktree_untouched() {
    let repo = Repo::new();
    repo.agent("feat/a", "main");
    let b = repo.agent("feat/b", "main");
    let backend = live(&[]);
    let surface = backend.add_surface(SESSION, 1, Some(&b));
    backend.script_screens(&surface, &[Some(MID_RESPONSE)]);
    let tip_b = repo.tip("feat/b");
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            with_test_command("true"),
            &backend,
            Some(session(&repo, &[("feat/b", &b)], None)),
            rebase(&["feat/a", "feat/b"]),
            &mut out,
        )
        .expect_err("skipped");

    assert_eq!(err.exit_code(), 3, "{err}");
    assert_eq!(line_for(&out, "feat/b"), "feat/b: skipped: agent busy");
    assert_eq!(repo.tip("feat/b"), tip_b);
    assert_eq!(git(&b, &["status", "--porcelain"]), "");
}

const TASKS_PATH: &str = "specs/002-feature/tasks.md";
const TASKS: &str = "# Tasks\n\n- [ ] T019 first\n- [ ] T020 second\n";

/// A shared task file on `main`, then `feat/a` ticking T019 and `feat/b`
/// ticking T020, each also committing its own source file. Returns `feat/b`'s
/// worktree.
fn ticking_pair(repo: &Repo) -> PathBuf {
    commit(&repo.root, TASKS_PATH, TASKS);
    let a = repo.agent("feat/a", "main");
    commit(
        &a,
        TASKS_PATH,
        "# Tasks\n\n- [x] T019 first\n- [ ] T020 second\n",
    );
    let b = repo.agent("feat/b", "main");
    commit(
        &b,
        TASKS_PATH,
        "# Tasks\n\n- [ ] T019 first\n- [x] T020 second\n",
    );
    b
}

/// "Ticks on adjacent lines of a shared tasks.md do not block the rebase"
/// and "The rebased task file carries both sides' ticks".
#[test]
#[serial]
fn adjacent_ticks_in_a_shared_tasks_md_are_rebased_as_their_union() {
    let repo = Repo::new();
    ticking_pair(&repo);
    let mut out = CaptureOutput::default();

    repo.finish(
        with_test_command("test -f feat-b.txt"),
        &FakeBackend::new(),
        None,
        rebase(&["feat/a", "feat/b"]),
        &mut out,
    )
    .expect("finish");

    assert_eq!(line_for(&out, "feat/b"), "feat/b: integrated after rebase");
    assert_eq!(
        git(&repo.root, &["show", &format!("main:{TASKS_PATH}")]),
        "# Tasks\n\n- [x] T019 first\n- [x] T020 second"
    );
    assert!(repo.root.join("feat-a.txt").exists() && repo.root.join("feat-b.txt").exists());
}

/// "Failing re-test restores the branch" and "A failing re-test after a
/// union restores the branch".
#[test]
#[serial]
fn a_failing_retest_restores_the_branch_and_leaves_the_target() {
    let repo = Repo::new();
    let b = ticking_pair(&repo);
    let (tip_a, tip_b) = (repo.tip("feat/a"), repo.tip("feat/b"));
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            with_test_command("echo boom; exit 1"),
            &FakeBackend::new(),
            None,
            rebase(&["feat/a", "feat/b"]),
            &mut out,
        )
        .expect_err("skipped");

    assert_eq!(err.exit_code(), 3, "{err}");
    assert_restored(&repo, "feat/b", &b, &tip_b);
    assert_eq!(
        repo.tip("main"),
        tip_a,
        "the target does not include feat/b"
    );
    let line = line_for(&out, "feat/b");
    assert!(
        line.starts_with("feat/b: skipped: tests failed after rebase") && line.contains("boom"),
        "{line}"
    );
}

/// "Failed rebase restores the branch": a `pre-rebase` hook makes a rebase
/// predicted clean fail when it runs.
#[test]
#[serial]
fn a_failed_rebase_restores_the_branch() {
    let repo = Repo::new();
    repo.agent("feat/a", "main");
    let b = repo.agent("feat/b", "main");
    repo.hook("pre-rebase", "echo refused by hook >&2; exit 1");
    let (tip_a, tip_b) = (repo.tip("feat/a"), repo.tip("feat/b"));
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            with_test_command("true"),
            &FakeBackend::new(),
            None,
            rebase(&["feat/a", "feat/b"]),
            &mut out,
        )
        .expect_err("skipped");

    assert_eq!(err.exit_code(), 3, "{err}");
    assert_restored(&repo, "feat/b", &b, &tip_b);
    assert_eq!(repo.tip("main"), tip_a);
    assert!(
        line_for(&out, "feat/b").starts_with("feat/b: skipped: rebase failed"),
        "{:?}",
        out.lines
    );
}

/// "One directive per skipped agent after the pass" and "No test command
/// means no mechanical rebase": with no test command configured, each
/// non-fast-forwardable branch is skipped with that reason.
#[test]
#[serial]
fn each_skipped_live_agent_gets_one_directive_naming_the_final_tip() {
    let repo = Repo::new();
    let (_broker, url, port) = spawn_broker();
    repo.agent("feat/a", "main");
    let b = repo.agent("feat/b", "main");
    let c = repo.agent("feat/c", "main");

    let err = repo
        .finish(
            PawConfig::default(),
            &live(&[&b, &c]),
            Some(session(
                &repo,
                &[("feat/b", &b), ("feat/c", &c)],
                Some(port),
            )),
            rebase(&["feat/a", "feat/b", "feat/c"]),
            &mut CaptureOutput::default(),
        )
        .expect_err("skipped");

    assert_eq!(err.exit_code(), 3, "{err}");
    let tip = repo.tip("main");
    let sent = feedback(&url);
    for id in ["feat-b", "feat-c"] {
        let to: Vec<_> = sent.iter().filter(|(agent, _)| agent == id).collect();
        assert_eq!(to.len(), 1, "exactly one directive for {id}: {sent:?}");
        assert!(to[0].1[0].contains(&tip[..12]), "{:?}", to[0].1);
        assert!(
            to[0].1[0].contains("no test command is configured"),
            "{:?}",
            to[0].1
        );
    }
    assert!(
        !sent.iter().any(|(agent, _)| agent == "feat-a"),
        "none for the integrated agent: {sent:?}"
    );
}

/// "An error stops the queue" and "A queue stopped mid-way still reports
/// what it did": a `post-merge` hook dirties the root checkout of the target
/// once the first branch lands.
#[test]
fn an_error_stops_the_queue_keeps_earlier_integrations_and_reports_them() {
    let repo = Repo::new();
    repo.agent("feat/a", "main");
    let b = repo.agent("feat/b", "feat/a");
    let c = repo.agent("feat/c", "feat/b");
    repo.hook("post-merge", "echo dirty >> README.md");
    let (tip_a, tip_b, tip_c) = (repo.tip("feat/a"), repo.tip("feat/b"), repo.tip("feat/c"));
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            PawConfig::default(),
            &FakeBackend::new(),
            None,
            FinishOptions {
                json: true,
                ..branches(&["feat/a", "feat/b", "feat/c"])
            },
            &mut out,
        )
        .expect_err("stopped");

    assert_eq!(err.exit_code(), 1);
    assert!(
        err.to_string().contains(&repo.root.display().to_string()),
        "names the dirty checkout: {err}"
    );
    let doc = document(&out);
    assert_eq!(
        outcomes(&doc),
        vec![("feat/a".to_string(), "integrated".to_string())]
    );
    assert_eq!(doc["error"], err.to_string(), "{doc}");
    assert_eq!(repo.tip("main"), tip_a, "feat/a stays integrated");
    assert_eq!((repo.tip("feat/b"), repo.tip("feat/c")), (tip_b, tip_c));
    assert!(b.exists() && c.exists(), "the rest is untouched");
}

/// A changelog long enough that edits to its first and last lines merge
/// cleanly.
fn changelog(first: &str, last: &str) -> String {
    let middle = (1..=12)
        .map(|n| format!("- entry {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{first}\n{middle}\n{last}\n")
}

/// "Queue document lists every branch and directive" and "Overlapping paths
/// are skipped even when merge-tree is clean": `feat/a` changes the
/// changelog's first line, `feat/b` only its own file, `feat/c` the
/// changelog's last line.
#[test]
#[serial]
fn the_queue_document_lists_every_branch_and_directive() {
    let repo = Repo::new();
    let (_broker, _url, port) = spawn_broker();
    commit(&repo.root, "CHANGELOG.md", &changelog("# top", "end"));
    let a = repo.agent("feat/a", "main");
    commit(&a, "CHANGELOG.md", &changelog("# top (a)", "end"));
    repo.agent("feat/b", "main");
    let c = repo.agent("feat/c", "main");
    commit(&c, "CHANGELOG.md", &changelog("# top", "end (c)"));
    let tip_c = repo.tip("feat/c");
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            with_test_command("true"),
            &live(&[&c]),
            Some(session(&repo, &[("feat/c", &c)], Some(port))),
            FinishOptions {
                json: true,
                ..rebase(&["feat/a", "feat/b", "feat/c"])
            },
            &mut out,
        )
        .expect_err("skipped");

    assert_eq!(err.exit_code(), 3, "{err}");
    let doc = document(&out);
    assert_eq!(
        outcomes(&doc),
        vec![
            ("feat/a".to_string(), "integrated".to_string()),
            ("feat/b".to_string(), "integrated_after_rebase".to_string()),
            ("feat/c".to_string(), "refused".to_string()),
        ]
    );
    assert_eq!(
        doc["branches"][2]["reason"],
        "overlapping paths changed on both sides: CHANGELOG.md"
    );
    assert_eq!(repo.tip("feat/c"), tip_c, "not rebased");
    let directives = doc["directives"].as_array().expect("directives");
    assert_eq!(directives.len(), 1, "{doc}");
    assert_eq!(directives[0]["branch"], "feat/c");
    assert!(doc["error"].is_null(), "{doc}");
}

/// A failure after a successful rebase and re-test — here the test command
/// dirties the target's checkout, so the fast-forward is refused as an error —
/// still returns the branch to its pre-rebase tip.
#[test]
#[serial]
fn an_integration_error_after_the_retest_restores_the_branch() {
    let repo = Repo::new();
    repo.agent("feat/a", "main");
    let b = repo.agent("feat/b", "main");
    let (tip_a, tip_b) = (repo.tip("feat/a"), repo.tip("feat/b"));
    let readme = repo.root.join("README.md");

    let err = repo
        .finish(
            with_test_command(&format!("echo dirty >> '{}'", readme.display())),
            &FakeBackend::new(),
            None,
            rebase(&["feat/a", "feat/b"]),
            &mut CaptureOutput::default(),
        )
        .expect_err("stopped");

    assert_eq!(err.exit_code(), 1, "{err}");
    assert_restored(&repo, "feat/b", &b, &tip_b);
    assert_eq!(repo.tip("main"), tip_a);
}

/// The target moving while the rebased branch is re-tested refuses the
/// fast-forward of a now-stale tip: the branch is restored and skipped.
#[test]
#[serial]
fn a_target_that_moves_during_the_retest_restores_and_skips_the_branch() {
    let repo = Repo::new();
    repo.agent("feat/a", "main");
    let b = repo.agent("feat/b", "main");
    let tip_b = repo.tip("feat/b");
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            with_test_command(&format!(
                "git -C '{}' commit -q --allow-empty -m moved",
                repo.root.display()
            )),
            &FakeBackend::new(),
            None,
            rebase(&["feat/a", "feat/b"]),
            &mut out,
        )
        .expect_err("skipped");

    assert_eq!(err.exit_code(), 3, "{err}");
    assert_eq!(
        line_for(&out, "feat/b"),
        "feat/b: skipped: the target moved during the re-test"
    );
    assert_restored(&repo, "feat/b", &b, &tip_b);
}

/// Uncommitted edits to a tracked file git-paw manages (under `.git-paw/`)
/// pass the precondition filter but never reach a rebase or a reset.
#[test]
#[serial]
fn uncommitted_tracked_managed_files_block_the_rebase_and_survive() {
    let repo = Repo::new();
    commit(&repo.root, ".git-paw/notes.md", "notes\n");
    repo.agent("feat/a", "main");
    let b = repo.agent("feat/b", "main");
    fs::write(b.join(".git-paw/notes.md"), "unsaved\n").expect("edit");
    let tip_b = repo.tip("feat/b");
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            with_test_command("true"),
            &FakeBackend::new(),
            None,
            rebase(&["feat/a", "feat/b"]),
            &mut out,
        )
        .expect_err("skipped");

    assert_eq!(err.exit_code(), 3, "{err}");
    assert_eq!(
        line_for(&out, "feat/b"),
        "feat/b: skipped: its worktree has uncommitted changes"
    );
    assert_eq!(repo.tip("feat/b"), tip_b);
    assert_eq!(
        fs::read_to_string(b.join(".git-paw/notes.md")).expect("read"),
        "unsaved\n"
    );
}

/// In a queue, a dirty worktree skips its branch untouched and the queue
/// carries on, instead of stopping every branch behind it.
#[test]
fn a_dirty_worktree_in_a_queue_is_skipped_and_the_queue_continues() {
    let repo = Repo::new();
    repo.agent("feat/a", "main");
    let b = repo.agent("feat/b", "feat/a");
    repo.agent("feat/c", "feat/b");
    fs::write(b.join("feat-b.txt"), "unsaved\n").expect("edit");
    let tip_c = repo.tip("feat/c");
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            PawConfig::default(),
            &FakeBackend::new(),
            None,
            branches(&["feat/a", "feat/b", "feat/c"]),
            &mut out,
        )
        .expect_err("skipped");

    assert_eq!(err.exit_code(), 3, "{err}");
    assert!(
        line_for(&out, "feat/b")
            .starts_with("feat/b: skipped: its worktree has uncommitted changes"),
        "{:?}",
        out.lines
    );
    assert_eq!(line_for(&out, "feat/c"), "feat/c: integrated");
    assert_eq!(repo.tip("main"), tip_c);
    assert_eq!(
        fs::read_to_string(b.join("feat-b.txt")).expect("read"),
        "unsaved\n"
    );
}

/// "With no reachable broker the queue SHALL print the directives instead".
#[test]
#[serial]
fn without_a_broker_the_directives_are_printed_and_reported() {
    let repo = Repo::new();
    repo.agent("feat/a", "main");
    let b = repo.agent("feat/b", "main");
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            PawConfig::default(),
            &live(&[&b]),
            Some(session(&repo, &[("feat/b", &b)], None)),
            FinishOptions {
                json: true,
                ..rebase(&["feat/a", "feat/b"])
            },
            &mut out,
        )
        .expect_err("skipped");

    assert_eq!(err.exit_code(), 3, "{err}");
    assert!(
        out.warnings
            .iter()
            .any(|w| w.starts_with("Rebase directive for 'feat/b'")),
        "{:?}",
        out.warnings
    );
    let doc = document(&out);
    let directives = doc["directives"].as_array().expect("directives");
    assert_eq!(directives.len(), 1, "{doc}");
    assert_eq!(directives[0]["branch"], "feat/b");
}

/// A single-branch finish sends no rebase directive on a refusal.
#[test]
fn a_single_branch_refusal_sends_no_directive() {
    let repo = Repo::new();
    let (_broker, url, port) = spawn_broker();
    let a = repo.agent("feat/a", "main");
    commit(&repo.root, "main.txt", "main\n");

    let err = repo
        .finish(
            PawConfig::default(),
            &live(&[&a]),
            Some(session(&repo, &[("feat/a", &a)], Some(port))),
            branches(&["feat/a"]),
            &mut CaptureOutput::default(),
        )
        .expect_err("refused");

    assert_eq!(err.exit_code(), 3, "{err}");
    assert!(feedback(&url).is_empty(), "{:?}", feedback(&url));
}

/// A branch moved by the test command itself is past the rebased tip, so it
/// is never reset: the queue stops, records it as not restored, and sends it
/// no rebase directive.
#[test]
#[serial]
fn a_branch_moved_during_the_retest_is_reported_unrestored_without_a_directive() {
    let repo = Repo::new();
    let (_broker, url, port) = spawn_broker();
    repo.agent("feat/a", "main");
    let b = repo.agent("feat/b", "main");
    let tip_a = repo.tip("feat/a");
    let mut out = CaptureOutput::default();

    let err = repo
        .finish(
            with_test_command("git commit -q --allow-empty -m moved"),
            &live(&[&b]),
            Some(session(&repo, &[("feat/b", &b)], Some(port))),
            rebase(&["feat/a", "feat/b"]),
            &mut out,
        )
        .expect_err("stopped");

    assert_eq!(err.exit_code(), 1, "{err}");
    assert!(
        line_for(&out, "feat/b").starts_with("feat/b: skipped: rebased but not restored"),
        "{:?}",
        out.lines
    );
    assert_eq!(repo.tip("main"), tip_a, "the target does not move");
    assert!(
        !feedback(&url).iter().any(|(agent, _)| agent == "feat-b"),
        "{:?}",
        feedback(&url)
    );
}
