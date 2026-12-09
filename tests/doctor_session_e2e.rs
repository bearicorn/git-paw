//! E2E coverage for doctor's Session group and `git paw doctor --fix`
//! (`preflight-diagnostics` + `session-state`, change
//! `session-state-reconciliation`): a real session, killed, reported, repaired
//! and recovered by `git paw start`.
//!
//! The test runs the real binary under an isolated `HOME` and its own tmux
//! socket ([`helpers::TmuxTestEnv`]), with `cat` as the stand-in CLI. Each
//! drift kind and repair is unit-tested over a recorded session and a fake
//! terminal in `src/doctor_tests.rs`.
//!
//! Skips when tmux is unavailable.

mod helpers;

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Output};
use std::time::Duration;

use assert_cmd::Command;
use git_paw::session::{Session, SessionStatus};
use serial_test::serial;
use tempfile::TempDir;

fn tmux_available() -> bool {
    let ok = StdCommand::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("skipping: tmux not available");
    }
    ok
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = StdCommand::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// A repository, an isolated `HOME`, and a private tmux socket.
struct Fixture {
    tmux: helpers::TmuxTestEnv,
    home: TempDir,
    _sandbox: TempDir,
    repo: PathBuf,
    session_name: String,
}

impl Fixture {
    /// A fresh repository named after `tag`, with `.git-paw/` ignored and a
    /// config that runs `cat` as the CLI (`broker` enables the broker).
    fn new(tag: &str, broker: bool) -> Self {
        let sandbox = TempDir::new().expect("sandbox");
        let project = format!("ssr-{tag}-{}", std::process::id());
        let repo = sandbox.path().join(&project);
        fs::create_dir_all(&repo).expect("create repo");
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@e.st"]);
        git(&repo, &["config", "user.name", "Test"]);
        fs::write(repo.join(".gitignore"), ".git-paw/\n").expect("write .gitignore");
        fs::write(repo.join("README.md"), "x").expect("write README");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        let repo = canon(&repo);

        fs::create_dir_all(repo.join(".git-paw")).expect("create .git-paw");
        let broker_section = if broker {
            format!("\n[broker]\nenabled = true\nport = {}\n", free_port())
        } else {
            String::new()
        };
        fs::write(
            repo.join(".git-paw/config.toml"),
            format!("default_cli = \"cat\"\n\n[clis.cat]\ncommand = \"cat\"\n{broker_section}"),
        )
        .expect("write config");

        Self {
            tmux: helpers::TmuxTestEnv::new(),
            home: TempDir::new().expect("home"),
            _sandbox: sandbox,
            repo,
            session_name: format!("paw-{project}"),
        }
    }

    fn sessions_dir(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.home
                .path()
                .join("Library/Application Support/git-paw/sessions")
        } else {
            self.home.path().join(".local/share/git-paw/sessions")
        }
    }

    /// Runs `git paw <args>` in the repository.
    fn paw(&self, args: &[&str]) -> Output {
        let mut command = Command::cargo_bin("git-paw").expect("binary exists");
        self.tmux.apply_assert(&mut command);
        command
            .current_dir(&self.repo)
            .env("HOME", self.home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .args(args)
            .timeout(helpers::LAUNCH_TIMEOUT)
            .output()
            .expect("run git-paw")
    }

    /// Runs `git paw doctor --json <args>`: `(exit code, document)`.
    fn doctor_json(&self, args: &[&str]) -> (i32, serde_json::Value) {
        let mut full = vec!["doctor", "--json"];
        full.extend_from_slice(args);
        let out = self.paw(&full);
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let doc = serde_json::from_str(&stdout)
            .unwrap_or_else(|e| panic!("doctor --json is one document ({e}):\n{stdout}"));
        (out.status.code().expect("exit code"), doc)
    }

    fn receipt(&self) -> Session {
        git_paw::session::load_session_from(
            &git_paw::domain::SessionName::from_recorded(self.session_name.clone()),
            &self.sessions_dir(),
        )
        .expect("read receipt")
        .expect("receipt exists")
    }

    /// Launches a real session with `branches` and waits for it to run.
    fn start(&self, branches: &str) {
        let out = self.paw(&["start", "--branches", branches, "--cli", "cat"]);
        assert!(
            out.status.success(),
            "start should succeed; stderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn tmux(&self, args: &[&str]) -> Output {
        let mut c = StdCommand::new("tmux");
        self.tmux.apply(&mut c);
        c.args(args).output().expect("run tmux")
    }

    /// `(pane_index, pane_pid, pane_current_path)` of every pane.
    fn panes(&self) -> Vec<(usize, String, PathBuf)> {
        let out = self.tmux(&[
            "list-panes",
            "-t",
            &format!("{}:0", self.session_name),
            "-F",
            "#{pane_index} #{pane_pid} #{pane_current_path}",
        ]);
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let mut parts = l.splitn(3, ' ');
                Some((
                    parts.next()?.parse().ok()?,
                    parts.next()?.to_string(),
                    PathBuf::from(parts.next()?),
                ))
            })
            .collect()
    }

    fn kill_terminal_session(&self) {
        let _ = self.tmux(&["kill-session", "-t", &self.session_name]);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.kill_terminal_session();
    }
}

fn check<'a>(doc: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    doc["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .find(|c| c["id"] == id)
        .unwrap_or_else(|| panic!("no check {id} in {doc}"))
}

fn branch_exists(repo: &Path, branch: &str) -> bool {
    !git(repo, &["branch", "--list", branch]).trim().is_empty()
}

/// Spec scenarios "A killed terminal session is reported with recovery
/// remedies", "A dead active record becomes stopped", "Repairs are listed and
/// the re-check is clean", "Stale session detected" and "Crash recovery
/// through repair then start".
#[test]
#[serial]
fn a_killed_session_is_reported_marked_stopped_and_recovered_by_start() {
    if !tmux_available() {
        return;
    }
    let fx = Fixture::new("killed", true);
    fx.start("feat/alpha,feat/beta");
    let worktrees: Vec<PathBuf> = fx
        .receipt()
        .worktrees
        .iter()
        .map(|w| w.worktree_path.as_path().to_path_buf())
        .collect();
    assert_eq!(worktrees.len(), 2);

    fx.kill_terminal_session();

    let (_, doc) = fx.doctor_json(&[]);
    assert!(
        doc["repairs"].is_null(),
        "repairs is null without --fix: {doc}"
    );
    assert_eq!(
        fx.receipt().status,
        SessionStatus::Active,
        "doctor without --fix repairs nothing"
    );
    let gone = check(&doc, "session.gone");
    assert_eq!(gone["status"], "warn", "{doc}");
    assert_eq!(gone["group"], "Session");
    let remedy = gone["remedy"].as_str().unwrap_or_default();
    for needle in [
        "git paw doctor --fix",
        "git paw start",
        "git paw purge --stale",
    ] {
        assert!(remedy.contains(needle), "remedy lacks {needle}: {remedy}");
    }
    assert!(
        doc["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["group"] == "Hygiene")
            .all(|c| !c["detail"]
                .as_str()
                .unwrap_or_default()
                .contains(&fx.session_name)),
        "Hygiene must not report the session: {doc}"
    );

    let fix = fx.paw(&["doctor", "--fix"]);
    let fix_out = String::from_utf8_lossy(&fix.stdout);
    assert!(
        fix_out.contains("fixed: mark-stopped"),
        "the status repair is listed as applied:\n{fix_out}"
    );
    assert!(
        fix_out
            .lines()
            .any(|l| l.contains('\u{2713}') && l.contains("terminal session")),
        "the re-checked Session group shows the gone check as ✓:\n{fix_out}"
    );

    assert_eq!(fx.receipt().status, SessionStatus::Stopped);
    for path in &worktrees {
        assert!(path.is_dir(), "{} must survive --fix", path.display());
    }
    for branch in ["feat/alpha", "feat/beta"] {
        assert!(
            branch_exists(&fx.repo, branch),
            "{branch} must survive --fix"
        );
    }

    let restart = fx.paw(&["start"]);
    let restart_out = String::from_utf8_lossy(&restart.stdout);
    assert!(
        restart.status.success() && restart_out.contains("Recovering session"),
        "start takes the recovery path; stdout:\n{restart_out}\nstderr:\n{}",
        String::from_utf8_lossy(&restart.stderr)
    );
    let mut owned = Vec::new();
    assert!(
        helpers::wait_until(Duration::from_secs(10), || {
            let panes = fx.panes();
            owned = worktrees
                .iter()
                .filter(|wt| panes.iter().any(|(_, _, p)| canon(p) == **wt))
                .cloned()
                .collect();
            owned.len() == worktrees.len()
        }),
        "every recorded worktree gets a surface again; owned {owned:?} of {worktrees:?}"
    );
    for path in &worktrees {
        assert!(path.is_dir(), "{} must survive recovery", path.display());
    }
    let _ = fx.paw(&["stop"]);
}
