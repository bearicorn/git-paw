//! `git paw finish` end to end (`git-branch-finish`): the real binary against
//! real repositories, with `HOME` isolated and `XDG_*` removed, and a private
//! tmux server per test ([`TmuxTestEnv`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use git_paw::broker::messages::BrokerMessage;
use git_paw::broker::{BrokerHandle, BrokerState, start_broker};
use git_paw::config::BrokerConfig;
use serde_json::Value;
use tempfile::TempDir;

mod helpers;
use helpers::{TestRepo, TmuxTestEnv, setup_test_repo};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?}: {}", text(&out.stderr));
    text(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str, content: &str) -> String {
    let path = dir.join(file);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("mkdir");
    }
    fs::write(&path, content).expect("write");
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

/// One agent recorded in the session receipt.
struct Agent {
    branch: &'static str,
    path: PathBuf,
    created: bool,
}

struct Fixture {
    repo: TestRepo,
    home: TempDir,
    tmux: TmuxTestEnv,
    session: String,
}

impl Fixture {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        Self {
            repo: setup_test_repo(),
            home: TempDir::new().expect("home"),
            tmux: TmuxTestEnv::new(),
            session: format!("paw-finish-{}-{n}", std::process::id()),
        }
    }

    fn root(&self) -> PathBuf {
        fs::canonicalize(self.repo.path()).expect("canonical root")
    }

    fn sandbox(&self) -> PathBuf {
        self.root().parent().expect("sandbox").to_path_buf()
    }

    fn tip(&self, rev: &str) -> String {
        git(&self.root(), &["rev-parse", rev])
    }

    fn branch_exists(&self, branch: &str) -> bool {
        Command::new("git")
            .current_dir(self.root())
            .args(["rev-parse", "--verify", &format!("refs/heads/{branch}")])
            .output()
            .expect("git")
            .status
            .success()
    }

    /// A worktree for `branch` — created from `main` by `git worktree add -b`
    /// when `created`, otherwise for a branch that already exists — with one
    /// commit of `<slug>.txt` on it.
    fn agent(&self, branch: &'static str, created: bool) -> Agent {
        let slug = branch.replace('/', "-");
        let path = self.sandbox().join(format!("wt-{slug}"));
        let p = path.to_string_lossy().into_owned();
        if created {
            git(&self.root(), &["worktree", "add", "-q", "-b", branch, &p]);
        } else {
            if !self.branch_exists(branch) {
                git(&self.root(), &["branch", branch]);
            }
            git(&self.root(), &["worktree", "add", "-q", &p, branch]);
        }
        let path = fs::canonicalize(&path).expect("canonical worktree");
        commit(&path, &format!("{slug}.txt"), &format!("{branch}\n"));
        Agent {
            branch,
            path,
            created,
        }
    }

    fn sessions_dir(&self) -> PathBuf {
        let dir = if cfg!(target_os = "macos") {
            self.home
                .path()
                .join("Library/Application Support/git-paw/sessions")
        } else {
            self.home.path().join(".local/share/git-paw/sessions")
        };
        fs::create_dir_all(&dir).expect("sessions dir");
        dir
    }

    fn receipt_path(&self) -> PathBuf {
        self.sessions_dir().join(format!("{}.json", self.session))
    }

    /// Writes the session receipt for `agents`.
    fn receipt(&self, status: &str, agents: &[&Agent], broker_port: Option<u16>) {
        let worktrees: Vec<Value> = agents
            .iter()
            .map(|a| {
                serde_json::json!({
                    "branch": a.branch,
                    "worktree_path": a.path.to_string_lossy(),
                    "cli": "sleep",
                    "branch_created": a.created,
                    "base_branch": if a.created { Some("main") } else { None },
                })
            })
            .collect();
        let mut json = serde_json::json!({
            "session_name": self.session,
            "repo_path": self.root().to_string_lossy(),
            "project_name": "finish",
            "created_at": "2026-05-01T00:00:00Z",
            "status": status,
            "mode": "bare",
            "layout": "grid",
            "worktrees": worktrees,
        });
        if let Some(port) = broker_port {
            json["broker_port"] = port.into();
            json["broker_bind"] = "127.0.0.1".into();
        }
        fs::write(
            self.receipt_path(),
            serde_json::to_string_pretty(&json).expect("serialize"),
        )
        .expect("write receipt");
    }

    fn session_branches(&self) -> Vec<String> {
        let raw = fs::read_to_string(self.receipt_path()).expect("read receipt");
        let doc: Value = serde_json::from_str(&raw).expect("receipt json");
        doc["worktrees"]
            .as_array()
            .expect("worktrees")
            .iter()
            .map(|w| w["branch"].as_str().expect("branch").to_string())
            .collect()
    }

    /// Starts the terminal session with one shell pane in `cwd`.
    fn terminal(&self, cwd: &Path) {
        let mut cmd = Command::new("tmux");
        let status = self
            .tmux
            .apply(&mut cmd)
            .args([
                "new-session",
                "-d",
                "-s",
                &self.session,
                "-x",
                "200",
                "-y",
                "50",
                "-c",
            ])
            .arg(cwd)
            .status()
            .expect("tmux");
        assert!(status.success(), "tmux new-session");
        // tmux reads the pane's path from its shell, which may not have
        // started yet; wait so tests see the surface at `cwd`.
        assert!(
            helpers::wait_until(std::time::Duration::from_secs(15), || {
                self.pane_paths().iter().any(|p| Path::new(p) == cwd)
            }),
            "the terminal pane never reported {}",
            cwd.display()
        );
    }

    fn pane_paths(&self) -> Vec<String> {
        let mut cmd = Command::new("tmux");
        let out = self
            .tmux
            .apply(&mut cmd)
            .args([
                "list-panes",
                "-s",
                "-t",
                &self.session,
                "-F",
                "#{pane_current_path}",
            ])
            .output()
            .expect("tmux");
        if !out.status.success() {
            return Vec::new();
        }
        text(&out.stdout).lines().map(str::to_string).collect()
    }

    fn finish_in(&self, dir: &Path, args: &[&str]) -> Output {
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("git-paw"));
        cmd.current_dir(dir)
            .env("HOME", self.home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("GIT_PAW_BROKER_URL");
        self.tmux.apply(&mut cmd);
        cmd.arg("finish").args(args).output().expect("run git-paw")
    }

    fn finish(&self, args: &[&str]) -> Output {
        self.finish_in(&self.root(), args)
    }

    /// Everything a refused finish must leave alone.
    fn snapshot(&self) -> (Vec<String>, String, Vec<String>) {
        let refs = git(
            &self.root(),
            &["for-each-ref", "--format=%(refname) %(objectname)"],
        );
        let worktrees = git(&self.root(), &["worktree", "list", "--porcelain"]);
        let branches = if self.receipt_path().exists() {
            self.session_branches()
        } else {
            Vec::new()
        };
        (
            refs.lines().map(str::to_string).collect(),
            worktrees,
            branches,
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let mut cmd = Command::new("tmux");
        let _ = self.tmux.apply(&mut cmd).args(["kill-server"]).output();
    }
}

fn assert_ok(out: &Output) {
    assert!(
        out.status.success(),
        "finish failed ({:?}):\nstdout: {}\nstderr: {}",
        out.status.code(),
        text(&out.stdout),
        text(&out.stderr)
    );
}

/// Diverges `main` from every branch cut before now with one commit of `file`.
fn advance_main(fx: &Fixture, file: &str, content: &str) -> String {
    commit(&fx.root(), file, content)
}

// --- 4.1 ---------------------------------------------------------------------

/// "Finish from the main working tree integrates and tears down".
#[test]
fn finish_fast_forwards_the_default_branch_and_tears_the_agent_down() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("active", &[&a], None);
    fx.terminal(&a.path);
    assert!(fx.pane_paths().iter().any(|p| Path::new(p) == a.path));
    let tip = fx.tip("feat/x");

    let out = fx.finish(&["feat/x"]);

    assert_ok(&out);
    assert_eq!(fx.tip("main"), tip);
    assert!(!a.path.exists(), "the worktree is removed");
    assert!(fx.session_branches().is_empty(), "the entry is dropped");
    assert!(
        !fx.pane_paths().iter().any(|p| Path::new(p) == a.path),
        "the agent's surface is closed"
    );
}

/// "Target checked out at the root and clean" and "Fast-forward succeeds".
#[test]
fn a_clean_root_checkout_follows_the_fast_forward_without_a_merge_commit() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);

    assert_ok(&fx.finish(&["feat/x"]));

    assert!(
        fx.root().join("feat-x.txt").exists(),
        "files follow the ref"
    );
    assert_eq!(
        git(
            &fx.root(),
            &["status", "--porcelain", "--untracked-files=no"]
        ),
        ""
    );
    let parents = git(&fx.root(), &["rev-list", "--parents", "-n", "1", "main"]);
    assert_eq!(
        parents.split_whitespace().count(),
        2,
        "no merge commit: {parents}"
    );
}

// --- 4.2 ---------------------------------------------------------------------

/// "Finish refuses to run inside a linked worktree".
#[test]
fn finish_from_inside_a_linked_worktree_changes_nothing() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    let before = fx.snapshot();

    let out = fx.finish_in(&a.path, &["feat/x"]);

    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains(&fx.root().display().to_string()),
        "names the main working tree: {}",
        text(&out.stderr)
    );
    assert_eq!(fx.snapshot(), before);
}

/// "Unknown branch is refused".
#[test]
fn an_unknown_branch_is_refused() {
    let fx = Fixture::new();
    let before = fx.snapshot();

    let out = fx.finish(&["feat/ghost"]);

    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("feat/ghost"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(fx.snapshot(), before);
}

/// "Conflicting policy flags are rejected".
#[test]
fn both_policy_flags_are_a_usage_error() {
    let fx = Fixture::new();
    fx.agent("feat/x", true);

    let out = fx.finish(&["feat/x", "--merge-commit", "--ff-only"]);

    assert_eq!(out.status.code(), Some(2), "clap usage error");
    assert!(
        text(&out.stderr).contains("cannot be used with"),
        "{}",
        text(&out.stderr)
    );
}

// --- 4.3 ---------------------------------------------------------------------

/// "Dirty worktree is refused with the file list".
#[test]
fn a_dirty_worktree_is_refused_with_the_file_list() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    commit(&a.path, "src/foo.rs", "fn main() {}\n");
    fx.receipt("stopped", &[&a], None);
    fs::write(a.path.join("src/foo.rs"), "fn main() { todo!() }\n").expect("write");
    let before = fx.snapshot();

    let out = fx.finish(&["feat/x"]);

    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("src/foo.rs"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(fx.snapshot(), before);
    assert!(a.path.exists());
}

/// "Only git-paw-managed files is clean".
#[test]
fn a_worktree_dirty_only_with_managed_files_is_clean() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    fs::create_dir_all(a.path.join(".git-paw")).expect("mkdir");
    fs::write(a.path.join(".git-paw/AGENTS.local.md"), "sidecar\n").expect("write");
    let tip = fx.tip("feat/x");

    assert_ok(&fx.finish(&["feat/x"]));
    assert_eq!(fx.tip("main"), tip);
}

/// "Detached worktree is refused".
#[test]
fn a_worktree_in_the_middle_of_a_rebase_is_refused() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    commit(&a.path, "README.md", "feat's readme\n");
    advance_main(&fx, "README.md", "main's readme\n");
    let rebase = Command::new("git")
        .current_dir(&a.path)
        .args(["rebase", "main"])
        .output()
        .expect("git rebase");
    assert!(!rebase.status.success(), "the rebase stops on its conflict");
    fx.receipt("stopped", &[&a], None);
    let before = fx.snapshot();

    let out = fx.finish(&["feat/x", "--merge-commit"]);

    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("is not on 'feat/x'"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(fx.snapshot(), before);
}

// --- 4.4 ---------------------------------------------------------------------

/// "Default target is the default branch" in a `master` repository.
#[test]
fn the_default_target_is_the_resolved_default_branch() {
    let fx = Fixture::new();
    git(&fx.root(), &["branch", "-m", "main", "master"]);
    git(&fx.root(), &["checkout", "-q", "-b", "feat/x"]);
    let tip = commit(&fx.root(), "x.txt", "x\n");
    git(&fx.root(), &["checkout", "-q", "master"]);

    assert_ok(&fx.finish(&["feat/x"]));

    assert_eq!(fx.tip("master"), tip);
}

/// "Missing target is created at the branch tip" and "Created branch is
/// deleted after integration".
#[test]
fn a_missing_target_is_created_and_the_created_branch_deleted() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    let tip = fx.tip("feat/x");
    let main = fx.tip("main");

    assert_ok(&fx.finish(&["feat/x", "--into", "pr/export"]));

    assert_eq!(fx.tip("pr/export"), tip);
    assert_eq!(fx.tip("main"), main, "the default branch is untouched");
    assert!(!a.path.exists());
    assert!(fx.session_branches().is_empty());
    assert!(
        !fx.branch_exists("feat/x"),
        "contained in pr/export, so deleted"
    );
}

/// "Invalid or self target is refused".
#[test]
fn an_invalid_or_self_target_is_refused() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    let before = fx.snapshot();

    for into in ["feat/x", "bad..name"] {
        let out = fx.finish(&["feat/x", "--into", into]);
        assert_eq!(out.status.code(), Some(1), "--into {into}");
        assert_eq!(fx.snapshot(), before, "--into {into}");
    }
}

// --- 4.5 ---------------------------------------------------------------------

/// "Diverged branch is refused with exit 3" and "Refused integration tears
/// nothing down".
#[test]
fn a_diverged_branch_is_refused_with_exit_3_and_nothing_torn_down() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("active", &[&a], None);
    fx.terminal(&a.path);
    advance_main(&fx, "main.txt", "main\n");
    let before = fx.snapshot();

    let out = fx.finish(&["feat/x"]);

    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let stderr = text(&out.stderr);
    assert!(stderr.contains("has 1 commit not in 'feat/x'"), "{stderr}");
    assert!(
        stderr.contains("Rebase") && stderr.contains("--merge-commit"),
        "{stderr}"
    );
    assert_eq!(fx.snapshot(), before);
    assert!(a.path.exists());
    assert!(fx.pane_paths().iter().any(|p| Path::new(p) == a.path));
}

/// "Already-integrated branch only tears down".
#[test]
fn an_already_integrated_branch_only_tears_down() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    git(&fx.root(), &["merge", "-q", "--ff-only", "feat/x"]);
    let main = fx.tip("main");

    let out = fx.finish(&["feat/x"]);

    assert_ok(&out);
    assert_eq!(fx.tip("main"), main, "the target does not move");
    assert!(
        text(&out.stdout).contains("already integrated"),
        "{}",
        text(&out.stdout)
    );
    assert!(!a.path.exists());
    assert!(fx.session_branches().is_empty());
}

// --- 4.6 ---------------------------------------------------------------------

fn merge_commit_config(fx: &Fixture) {
    let dir = fx.root().join(".git-paw");
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(
        dir.join("config.toml"),
        "[finish]\nstrategy = \"merge-commit\"\n",
    )
    .expect("write config");
}

/// "Config selects merge commits".
#[test]
fn the_merge_commit_strategy_creates_a_merge_with_both_parents() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    merge_commit_config(&fx);
    let main_before = advance_main(&fx, "main.txt", "main\n");
    let tip = fx.tip("feat/x");

    assert_ok(&fx.finish(&["feat/x"]));

    let parents = git(&fx.root(), &["rev-list", "--parents", "-n", "1", "main"]);
    let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
    assert_eq!(parents, vec![main_before.as_str(), tip.as_str()]);
}

/// "Flag overrides config".
#[test]
fn ff_only_overrides_the_configured_merge_commit_strategy() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    merge_commit_config(&fx);
    advance_main(&fx, "main.txt", "main\n");
    let before = fx.snapshot();

    let out = fx.finish(&["feat/x", "--ff-only"]);

    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert_eq!(fx.snapshot(), before);
}

/// "Conflicting merge is refused".
#[test]
fn a_conflicting_merge_is_refused_naming_the_paths_with_no_merge_state() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    commit(&a.path, "src/lib.rs", "feat\n");
    fx.receipt("stopped", &[&a], None);
    advance_main(&fx, "src/lib.rs", "main\n");
    let before = fx.snapshot();

    let out = fx.finish(&["feat/x", "--merge-commit"]);

    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("src/lib.rs"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(fx.snapshot(), before);
    let git_dir = git(&fx.root(), &["rev-parse", "--absolute-git-dir"]);
    assert!(!Path::new(&git_dir).join("MERGE_HEAD").exists());
    assert_eq!(
        git(
            &fx.root(),
            &["status", "--porcelain", "--untracked-files=no"]
        ),
        ""
    );
    assert_eq!(
        fs::read_to_string(fx.root().join("src/lib.rs")).unwrap(),
        "main\n"
    );
}

// --- 4.7 ---------------------------------------------------------------------

/// "Target checked out at the root with a dirty checkout".
#[test]
fn a_dirty_root_checkout_of_the_target_is_refused_naming_it() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    fs::write(fx.root().join("README.md"), "edited\n").expect("write");
    let before = fx.snapshot();

    let out = fx.finish(&["feat/x"]);

    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains(&fx.root().display().to_string()),
        "{stderr}"
    );
    assert!(stderr.contains("README.md"), "{stderr}");
    assert_eq!(fx.snapshot(), before);
}

/// "Target not checked out moves by compare-and-swap".
#[test]
fn a_target_checked_out_nowhere_moves_without_switching_any_checkout() {
    let fx = Fixture::new();
    git(&fx.root(), &["branch", "release", "main"]);
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    let tip = fx.tip("feat/x");
    let main = fx.tip("main");

    assert_ok(&fx.finish(&["feat/x", "--into", "release"]));

    assert_eq!(fx.tip("release"), tip);
    assert_eq!(git(&fx.root(), &["branch", "--show-current"]), "main");
    assert_eq!(fx.tip("main"), main);
}

// --- 4.7a --------------------------------------------------------------------

/// "Finishing an agent after the session was stopped".
#[test]
fn an_agent_of_a_stopped_session_is_integrated_and_torn_down() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    let tip = fx.tip("feat/x");

    let out = fx.finish(&["feat/x"]);

    assert_ok(&out);
    assert_eq!(fx.tip("main"), tip);
    assert!(!a.path.exists());
    assert!(fx.session_branches().is_empty());
    let stderr = text(&out.stderr).to_lowercase();
    for word in ["tmux", "surface", "pane", "error"] {
        assert!(
            !stderr.contains(word),
            "no surface complaint ({word}): {stderr}"
        );
    }
}

// --- 4.8 ---------------------------------------------------------------------

/// "Pre-existing branch is kept".
#[test]
fn a_pre_existing_branch_is_kept_after_its_worktree_is_removed() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", false);
    fx.receipt("stopped", &[&a], None);

    assert_ok(&fx.finish(&["feat/x"]));

    assert!(!a.path.exists());
    assert!(fx.branch_exists("feat/x"));
}

/// "Unmanaged worktree is left in place".
#[test]
fn an_unmanaged_worktree_is_integrated_and_left_in_place() {
    let fx = Fixture::new();
    let a = fx.agent("feat/y", true);
    let tip = fx.tip("feat/y");

    let out = fx.finish(&["feat/y"]);

    assert_ok(&out);
    assert_eq!(fx.tip("main"), tip);
    assert!(a.path.exists());
    assert!(
        text(&out.stderr).contains("left in place"),
        "{}",
        text(&out.stderr)
    );
}

// --- 4.9 ---------------------------------------------------------------------

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {}", text(&out.stdout)))
}

/// "finish --json reports an integration".
#[test]
fn finish_json_reports_an_integration() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    let tip = fx.tip("feat/x");

    let out = fx.finish(&["feat/x", "--json"]);

    assert_ok(&out);
    let doc = json(&out);
    assert_eq!(doc["schema_version"], 1);
    assert_eq!(doc["target"], "main");
    assert_eq!(doc["target_created"], false);
    assert_eq!(doc["strategy"], "ff-only");
    assert_eq!(doc["broker_notified"], false);
    let branches = doc["branches"].as_array().expect("branches");
    assert_eq!(branches.len(), 1);
    let b = &branches[0];
    assert_eq!(b["branch"], "feat/x");
    assert_eq!(b["outcome"], "integrated");
    assert!(b["reason"].is_null());
    assert_eq!(b["target_tip"], tip.as_str());
    assert_eq!(b["worktree_removed"], true);
    assert_eq!(b["branch_deleted"], true);
}

/// "A refused integration prints the document and exits 3".
#[test]
fn finish_json_prints_a_refusal_and_exits_3() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    advance_main(&fx, "main.txt", "main\n");

    let out = fx.finish(&["feat/x", "--json"]);

    assert_eq!(out.status.code(), Some(3));
    let b = &json(&out)["branches"][0];
    assert_eq!(b["outcome"], "refused");
    assert!(b["reason"].is_string());
}

/// "A failed finish prints nothing on stdout".
#[test]
fn finish_json_with_a_dirty_worktree_leaves_stdout_empty() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    fs::write(a.path.join("dirty.txt"), "dirty\n").expect("write");

    let out = fx.finish(&["feat/x", "--json"]);

    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty(), "stdout: {}", text(&out.stdout));
    assert!(
        text(&out.stderr).contains("dirty.txt"),
        "{}",
        text(&out.stderr)
    );
}

// --- 4.10 --------------------------------------------------------------------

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
            ..Default::default()
        };
        match start_broker(&config, BrokerState::new(None), Vec::new()) {
            Ok(handle) => return (handle, format!("http://127.0.0.1:{port}"), port),
            Err(_) if attempts < 10 => attempts += 1,
            Err(e) => panic!("failed to start test broker: {e}"),
        }
    }
}

/// "Live broker receives advanced-main".
#[test]
fn a_live_broker_receives_one_advanced_main() {
    let fx = Fixture::new();
    let (_broker, url, port) = spawn_broker();
    let a = fx.agent("feat/x", true);
    fx.receipt("active", &[&a], Some(port));
    let tip = fx.tip("feat/x");

    let out = fx.finish(&["feat/x", "--json"]);

    assert_ok(&out);
    assert_eq!(json(&out)["broker_notified"], true);
    let page = git_paw::broker::client::BrokerClient::new(url)
        .log_page(0, None)
        .expect("read broker log");
    let advanced: Vec<_> = page
        .entries
        .iter()
        .filter_map(|e| match &e.message {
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
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);

    let out = fx.finish(&["feat/x"]);

    assert_ok(&out);
    let stderr = text(&out.stderr);
    let warnings: Vec<&str> = stderr.lines().filter(|l| l.contains("broker")).collect();
    assert_eq!(warnings.len(), 1, "{stderr}");
}

// --- teardown re-check -------------------------------------------------------

/// Work the agent wrote after the precondition check — here by a
/// `post-merge` hook that runs while the default branch is integrated — is
/// never removed: the worktree and its session entry are kept and reported.
#[test]
fn work_written_after_the_check_keeps_the_worktree_and_session_entry() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a], None);
    let common = git(
        &fx.root(),
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let hook = Path::new(&common).join("hooks/post-merge");
    fs::create_dir_all(hook.parent().expect("hooks dir")).expect("mkdir");
    fs::write(
        &hook,
        format!("#!/bin/sh\necho late > '{}/late.txt'\n", a.path.display()),
    )
    .expect("write hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let tip = fx.tip("feat/x");

    let out = fx.finish(&["feat/x", "--json"]);

    assert_ok(&out);
    assert_eq!(fx.tip("main"), tip, "the integration itself stands");
    assert!(a.path.join("late.txt").exists(), "the late work is kept");
    assert_eq!(fx.session_branches(), vec!["feat/x".to_string()]);
    assert!(fx.branch_exists("feat/x"));
    assert!(
        text(&out.stderr).contains("late.txt"),
        "{}",
        text(&out.stderr)
    );
    let b = &json(&out)["branches"][0];
    assert_eq!(b["worktree_removed"], false);
    assert_eq!(b["branch_deleted"], false);
}
