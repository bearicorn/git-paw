//! `git paw finish` as a merge queue end to end (`git-branch-finish`): the
//! real binary against real repositories, with `HOME` isolated, `XDG_*`
//! removed, and a private tmux server per test ([`TmuxTestEnv`]).
//!
//! Only the queue's normal path and what needs a real process (Ctrl-C) run
//! here. Every other queue behaviour is tested in-process in
//! `src/commands/finish/run_tests.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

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
    fs::write(dir.join(file), content).expect("write");
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

/// One agent recorded in the session receipt.
struct Agent {
    branch: &'static str,
    path: PathBuf,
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
            session: format!("paw-queue-{}-{n}", std::process::id()),
        }
    }

    fn root(&self) -> PathBuf {
        fs::canonicalize(self.repo.path()).expect("canonical root")
    }

    fn tip(&self, rev: &str) -> String {
        git(&self.root(), &["rev-parse", rev])
    }

    /// A worktree for a new `branch` cut from `from`, with one commit of
    /// `<slug>.txt` on it.
    fn agent_from(&self, branch: &'static str, from: &str) -> Agent {
        let slug = branch.replace('/', "-");
        let path = self
            .root()
            .parent()
            .expect("sandbox")
            .join(format!("wt-{slug}"));
        git(
            &self.root(),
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
        let path = fs::canonicalize(&path).expect("canonical worktree");
        commit(&path, &format!("{slug}.txt"), &format!("{branch}\n"));
        Agent { branch, path }
    }

    fn agent(&self, branch: &'static str) -> Agent {
        self.agent_from(branch, "main")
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

    /// Writes the session receipt for `agents`, in this order.
    fn receipt(&self, agents: &[&Agent]) {
        let worktrees: Vec<Value> = agents
            .iter()
            .map(|a| {
                serde_json::json!({
                    "branch": a.branch,
                    "worktree_path": a.path.to_string_lossy(),
                    "cli": "claude",
                    "branch_created": true,
                    "base_branch": "main",
                })
            })
            .collect();
        let json = serde_json::json!({
            "session_name": self.session,
            "repo_path": self.root().to_string_lossy(),
            "project_name": "queue",
            "created_at": "2026-05-01T00:00:00Z",
            "status": "active",
            "mode": "bare",
            "layout": "grid",
            "worktrees": worktrees,
        });
        fs::write(
            self.sessions_dir().join(format!("{}.json", self.session)),
            serde_json::to_string_pretty(&json).expect("serialize"),
        )
        .expect("write receipt");
    }

    fn tmux(&self) -> Command {
        let mut cmd = Command::new("tmux");
        self.tmux.apply(&mut cmd);
        cmd
    }

    fn config(&self, test_command: &str) {
        let dir = self.root().join(".git-paw");
        fs::create_dir_all(&dir).expect("mkdir");
        fs::write(
            dir.join("config.toml"),
            format!("[orchestrator.gates]\ntest_command = \"{test_command}\"\n"),
        )
        .expect("write config");
    }

    fn finish(&self, args: &[&str]) -> Output {
        self.finish_cmd(args).output().expect("run git-paw")
    }

    fn finish_cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("git-paw"));
        cmd.current_dir(self.root())
            .env("HOME", self.home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("GIT_PAW_BROKER_URL");
        self.tmux.apply(&mut cmd);
        cmd.arg("finish").args(args);
        cmd
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.tmux().args(["kill-server"]).output();
    }
}

fn describe(out: &Output) -> String {
    format!(
        "exit {:?}\nstdout: {}\nstderr: {}",
        out.status.code(),
        text(&out.stdout),
        text(&out.stderr)
    )
}

/// "Branches integrate in the given order".
#[test]
fn a_queue_integrates_branches_in_the_given_order() {
    let fx = Fixture::new();
    let a = fx.agent("feat/a");
    let b = fx.agent_from("feat/b", "feat/a");
    fx.receipt(&[&a, &b]);
    let tip_b = fx.tip("feat/b");

    let out = fx.finish(&["feat/a", "feat/b"]);

    assert!(out.status.success(), "{}", describe(&out));
    assert_eq!(fx.tip("main"), tip_b);
    assert!(!a.path.exists() && !b.path.exists(), "both are torn down");
    let stdout = text(&out.stdout);
    let a_line = stdout.find("feat/a: integrated").expect("a line");
    let b_line = stdout.find("feat/b: integrated").expect("b line");
    assert!(a_line < b_line, "{stdout}");
}

fn assert_restored(fx: &Fixture, agent: &Agent, tip: &str) {
    assert_eq!(fx.tip(agent.branch), tip, "back at the pre-rebase tip");
    assert_eq!(
        git(&agent.path, &["branch", "--show-current"]),
        agent.branch
    );
    assert_eq!(git(&agent.path, &["status", "--porcelain"]), "");
    let git_dir = PathBuf::from(git(&agent.path, &["rev-parse", "--absolute-git-dir"]));
    assert!(
        !git_dir.join("rebase-merge").exists() && !git_dir.join("rebase-apply").exists(),
        "no rebase in progress"
    );
}

/// Ctrl-C while the rebased branch is re-tested kills the test command,
/// restores the branch and exits 130.
#[test]
fn an_interrupt_during_the_retest_kills_the_test_and_restores_the_branch() {
    let fx = Fixture::new();
    let marker = TempDir::new().expect("marker dir");
    let pid_file = marker.path().join("test.pid");
    fx.config(&format!("echo $$ > '{}'; sleep 60", pid_file.display()));
    let a = fx.agent("feat/a");
    let b = fx.agent("feat/b");
    fx.receipt(&[&a, &b]);
    let (tip_a, tip_b) = (fx.tip("feat/a"), fx.tip("feat/b"));

    let child = fx
        .finish_cmd(&["--rebase", "feat/a", "feat/b"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn git-paw");
    let deadline = Instant::now() + Duration::from_secs(30);
    let test_pid = loop {
        if let Some(pid) = fs::read_to_string(&pid_file)
            .ok()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "the test command never started");
        std::thread::sleep(Duration::from_millis(100));
    };
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill");
    assert!(sent.success());
    let out = child.wait_with_output().expect("wait");

    assert_eq!(out.status.code(), Some(130), "{}", describe(&out));
    assert!(
        text(&out.stderr).contains("interrupted: restored 'feat/b'"),
        "{}",
        describe(&out)
    );
    assert_restored(&fx, &b, &tip_b);
    assert_eq!(fx.tip("main"), tip_a);
    let alive = Command::new("kill")
        .args(["-0", &test_pid])
        .stderr(std::process::Stdio::null())
        .status()
        .expect("kill -0");
    assert!(!alive.success(), "the test command was killed");
}
