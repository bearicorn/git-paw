//! End-to-end tests for the resume summary `git paw start` prints when it
//! resumes a session (`session-state`: "Start prints a resume summary when it
//! resumes a session").
//!
//! Each test drives the real binary against a real repository and an
//! isolated tmux socket, with `HOME` pointed at a temp dir and the XDG
//! variables cleared, so the session store is the test's own. The agent CLI
//! is a stand-in script that ignores its arguments and stays alive.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::Duration;

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

mod helpers;
use helpers::*;

fn tmux_available() -> bool {
    which::which("tmux").is_ok()
}

fn git(dir: &Path, args: &[&str]) {
    let out = StdCommand::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn sessions_dir_for(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    }
}

/// The repository, its isolated `HOME` and tmux socket, and the stand-in
/// agent CLI registered as `agent` (with a resume template) in the config.
struct Fixture {
    repo: TestRepo,
    home: TempDir,
    tmux: TmuxTestEnv,
}

impl Fixture {
    fn new() -> Self {
        let repo = setup_test_repo();
        let home = TempDir::new().expect("home tempdir");
        let script = home.path().join("agent.sh");
        fs::write(&script, "#!/bin/sh\nexec cat\n").expect("write agent script");
        let mut perms = fs::metadata(&script).expect("stat script").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        fs::set_permissions(&script, perms).expect("chmod script");

        let paw_dir = repo.path().join(".git-paw");
        fs::create_dir_all(&paw_dir).expect("create .git-paw");
        fs::write(
            paw_dir.join("config.toml"),
            format!(
                "default_cli = \"agent\"\n\n[broker]\nenabled = false\n\n[clis.agent]\n\
                 command = \"{}\"\nresume_args = \"--resume {{{{SESSION_ID}}}}\"\n",
                script.display()
            ),
        )
        .expect("write config");
        Self {
            repo,
            home,
            tmux: tmux_test_env(),
        }
    }

    fn repo(&self) -> &Path {
        self.repo.path()
    }

    /// Creates `branch` with `commits` commits past `main`, checked out in a
    /// sibling worktree, and returns the worktree path.
    fn worktree(&self, branch: &str, commits: usize) -> PathBuf {
        let repo = self.repo();
        let path = repo
            .parent()
            .expect("repo has a parent")
            .join(branch.replace('/', "-"));
        git(
            repo,
            &["worktree", "add", "-b", branch, path.to_str().unwrap()],
        );
        for i in 0..commits {
            fs::write(path.join(format!("work-{i}.txt")), "line\n").expect("write work");
            git(&path, &["add", "."]);
            git(&path, &["commit", "-m", &format!("work {i}")]);
        }
        canonical(&path)
    }

    /// Writes a stopped session receipt naming `agents`
    /// (`(branch, worktree, cli session id)`).
    fn seed_stopped_session(&self, name: &str, agents: &[(&str, &Path, Option<&str>)]) {
        self.seed_session(name, "stopped", agents);
    }

    /// Writes a session receipt with `status` naming `agents`, as
    /// [`Self::seed_stopped_session`] does.
    fn seed_session(&self, name: &str, status: &str, agents: &[(&str, &Path, Option<&str>)]) {
        let worktrees: Vec<serde_json::Value> = agents
            .iter()
            .map(|(branch, path, id)| {
                let mut entry = serde_json::json!({
                    "branch": branch,
                    "worktree_path": path.to_string_lossy(),
                    "cli": "agent",
                    "branch_created": true,
                });
                if let Some(id) = id {
                    entry["cli_session_id"] = serde_json::json!(id);
                }
                entry
            })
            .collect();
        let session = serde_json::json!({
            "session_name": name,
            "repo_path": canonical(self.repo()).to_string_lossy(),
            "project_name": "repo",
            "created_at": "2026-01-01T00:00:00Z",
            "status": status,
            "mode": "bare",
            "worktrees": worktrees,
        });
        let dir = sessions_dir_for(self.home.path());
        fs::create_dir_all(&dir).expect("create sessions dir");
        fs::write(
            dir.join(format!("{name}.json")),
            serde_json::to_string_pretty(&session).expect("serialize session"),
        )
        .expect("write session");
    }

    /// Runs `git paw <args>` non-interactively and returns its stdout,
    /// asserting it succeeded.
    fn run(&self, args: &[&str]) -> String {
        let mut cmd = Command::cargo_bin("git-paw").expect("binary exists");
        self.tmux.apply_assert(&mut cmd);
        let out = cmd
            .current_dir(self.repo())
            .env("HOME", self.home.path())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .args(args)
            .timeout(Duration::from_secs(60))
            .output()
            .expect("run git paw");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "git paw {} failed\nstdout:\n{stdout}\nstderr:\n{}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
        stdout
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let mut kill = StdCommand::new("tmux");
        self.tmux.apply(&mut kill);
        let _ = kill.arg("kill-server").output();
    }
}

/// The summary line naming `branch`.
fn line_for<'a>(stdout: &'a str, branch: &str) -> &'a str {
    stdout
        .lines()
        .find(|l| l.split_whitespace().next() == Some(branch))
        .unwrap_or_else(|| panic!("no summary line for {branch}:\n{stdout}"))
}

fn assert_line_has(line: &str, needles: &[&str]) {
    for needle in needles {
        assert!(line.contains(needle), "{needle:?} missing from: {line}");
    }
}

/// Spec scenarios "Recovered session shows resume mode and work per agent",
/// "Missing worktree is flagged", "Detached start prints the summary before
/// the attach hint" and, after a pause, "Paused session restart prints the
/// summary".
#[test]
#[serial]
fn resuming_a_session_prints_each_agents_resume_mode_and_work() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let fx = Fixture::new();
    let wt_a = fx.worktree("feat/a", 3);
    fs::write(wt_a.join("dirty-1.txt"), "x\n").expect("write dirty file");
    fs::write(wt_a.join("work-0.txt"), "changed\n").expect("modify tracked file");
    let wt_b = fx.worktree("feat/b", 0);
    let wt_c = fx.worktree("feat/c", 0);
    fs::remove_dir_all(&wt_c).expect("delete feat/c's worktree by hand");
    fx.seed_stopped_session(
        "paw-resume-summary",
        &[
            (
                "feat/a",
                &wt_a,
                Some("3f2c1a90-aaaa-4bbb-8ccc-1234567890ab"),
            ),
            ("feat/b", &wt_b, None),
            ("feat/c", &wt_c, None),
        ],
    );

    let recovered = fx.run(&["start"]);
    assert_line_has(
        line_for(&recovered, "feat/a"),
        &[
            "agent",
            "resumes session 3f2c1a90-aaaa-4bbb-8ccc-1234567890ab",
            "2 uncommitted",
            "3 ahead",
            "3 files changed +3 -0",
        ],
    );
    assert_line_has(
        line_for(&recovered, "feat/b"),
        &["agent", "starts fresh", "0 uncommitted", "0 ahead"],
    );
    assert_line_has(
        line_for(&recovered, "feat/c"),
        &["worktree missing", "git paw doctor"],
    );
    let summary_at = recovered
        .find("Resume summary:")
        .unwrap_or_else(|| panic!("no summary header:\n{recovered}"));
    let hint_at = recovered
        .find("Attach with")
        .unwrap_or_else(|| panic!("no attach hint:\n{recovered}"));
    assert!(
        summary_at < hint_at,
        "summary precedes the hint:\n{recovered}"
    );

    // A pane shows its shell until the agent script execs `cat`; pausing
    // before then records a session whose agents read as exited, which the
    // next start would recover instead of restarting from pause.
    for pane in 0..3 {
        wait_for_pane_command(
            &fx.tmux,
            &format!("paw-resume-summary:0.{pane}"),
            "cat",
            Duration::from_secs(15),
        );
    }
    fx.run(&["pause"]);
    let restarted = fx.run(&["start"]);
    assert!(
        restarted.contains("Restarting paused session"),
        "the second start restarts from pause:\n{restarted}"
    );
    for branch in ["feat/a", "feat/b"] {
        assert_line_has(line_for(&restarted, branch), &["running"]);
    }
    let summary_at = restarted
        .find("Resume summary:")
        .unwrap_or_else(|| panic!("no summary header:\n{restarted}"));
    assert!(
        summary_at < restarted.find("Attach with").expect("attach hint"),
        "summary precedes the hint:\n{restarted}"
    );
}

/// Spec scenario "Fresh launch prints no summary".
#[test]
#[serial]
fn a_fresh_launch_prints_no_resume_summary() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let fx = Fixture::new();
    let stdout = fx.run(&["start", "--cli", "agent", "--branches", "feat/x"]);
    assert!(
        stdout.contains("Attach with"),
        "the fresh launch came up detached:\n{stdout}"
    );
    assert!(
        !stdout.contains("Resume summary"),
        "a fresh launch prints no resume summary:\n{stdout}"
    );
}

/// A stale session (receipt `active`, tmux session gone) is recovered on its
/// existing worktrees, so its uncommitted work survives and `start` prints
/// the resume summary as for any other recovery.
#[test]
#[serial]
fn recovering_a_stale_session_keeps_its_work_and_prints_the_resume_summary() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let fx = Fixture::new();
    let wt_a = fx.worktree("feat/a", 1);
    let dirty = wt_a.join("uncommitted.txt");
    fs::write(&dirty, "keep me\n").expect("write uncommitted file");
    // No tmux session by this name exists on the test's socket, so the
    // `active` receipt is stale.
    fx.seed_session("paw-resume-stale", "active", &[("feat/a", &wt_a, None)]);

    let stdout = fx.run(&["start"]);
    assert!(
        wt_a.is_dir(),
        "the stale session's worktree is kept:\n{stdout}"
    );
    assert_eq!(
        fs::read_to_string(&dirty).expect("the uncommitted file survives"),
        "keep me\n"
    );
    assert!(
        stdout.contains("Resume summary:"),
        "a stale recovery prints the resume summary:\n{stdout}"
    );
    assert_line_has(
        line_for(&stdout, "feat/a"),
        &["agent", "starts fresh", "1 uncommitted", "1 ahead"],
    );
}
