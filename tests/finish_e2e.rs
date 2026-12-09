//! `git paw finish` end to end (`git-branch-finish`): the real binary against
//! real repositories, with `HOME` isolated and `XDG_*` removed, and a private
//! tmux server per test ([`TmuxTestEnv`]).
//!
//! Only what needs the session store under `HOME` and a real process runs
//! here: tearing a recorded agent down. Everything else `finish` decides is
//! tested in-process in `src/commands/finish/run_tests.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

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
    fn receipt(&self, status: &str, agents: &[&Agent]) {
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
        let json = serde_json::json!({
            "session_name": self.session,
            "repo_path": self.root().to_string_lossy(),
            "project_name": "finish",
            "created_at": "2026-05-01T00:00:00Z",
            "status": status,
            "mode": "bare",
            "layout": "grid",
            "worktrees": worktrees,
        });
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

    fn finish(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("git-paw"));
        cmd.current_dir(self.root())
            .env("HOME", self.home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("GIT_PAW_BROKER_URL");
        self.tmux.apply(&mut cmd);
        cmd.arg("finish").args(args).output().expect("run git-paw")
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

// --- normal path -------------------------------------------------------------

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {}", text(&out.stdout)))
}

/// "Finish from the main working tree integrates and tears down", "Target
/// checked out at the root and clean", "Fast-forward succeeds" and "finish
/// --json reports an integration".
#[test]
fn finish_fast_forwards_the_default_branch_and_tears_the_agent_down() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("active", &[&a]);
    fx.terminal(&a.path);
    assert!(fx.pane_paths().iter().any(|p| Path::new(p) == a.path));
    let tip = fx.tip("feat/x");

    let out = fx.finish(&["feat/x", "--json"]);

    assert_ok(&out);
    assert_eq!(fx.tip("main"), tip);
    assert!(!a.path.exists(), "the worktree is removed");
    assert!(fx.session_branches().is_empty(), "the entry is dropped");
    assert!(
        !fx.pane_paths().iter().any(|p| Path::new(p) == a.path),
        "the agent's surface is closed"
    );
    assert!(
        fx.root().join("feat-x.txt").exists(),
        "the root checkout's files follow the ref"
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

/// "Missing target is created at the branch tip", "Created branch is deleted
/// after integration" and "Finishing an agent after the session was
/// stopped".
#[test]
fn a_missing_target_is_created_and_the_created_branch_deleted() {
    let fx = Fixture::new();
    let a = fx.agent("feat/x", true);
    fx.receipt("stopped", &[&a]);
    let tip = fx.tip("feat/x");
    let main = fx.tip("main");

    let out = fx.finish(&["feat/x", "--into", "pr/export"]);

    assert_ok(&out);
    assert_eq!(fx.tip("pr/export"), tip);
    assert_eq!(fx.tip("main"), main, "the default branch is untouched");
    assert!(!a.path.exists());
    assert!(fx.session_branches().is_empty());
    assert!(
        !fx.branch_exists("feat/x"),
        "contained in pr/export, so deleted"
    );
    let stderr = text(&out.stderr).to_lowercase();
    for word in ["tmux", "surface", "pane", "error"] {
        assert!(
            !stderr.contains(word),
            "no surface complaint ({word}): {stderr}"
        );
    }
}
