//! E2E coverage for doctor's Session group and `git paw doctor --fix`
//! (`preflight-diagnostics` + `session-state`, change
//! `session-state-reconciliation`).
//!
//! Every test runs the real binary under an isolated `HOME` and its own tmux
//! socket ([`helpers::TmuxTestEnv`]). Sessions whose terminal must be gone are
//! hand-written receipts on a socket with no server; sessions that must be
//! live are real `git paw start` launches with `cat` as the stand-in CLI.
//!
//! Skips the tmux-dependent tests when tmux is unavailable.

mod helpers;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Output};
use std::time::{Duration, SystemTime};

use assert_cmd::Command;
use git_paw::session::{Session, SessionMode, SessionStatus, WorktreeEntry};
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
    sandbox: TempDir,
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
            sandbox,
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

    fn session_file(&self) -> PathBuf {
        self.sessions_dir()
            .join(format!("{}.json", self.session_name))
    }

    fn discovery_file(&self) -> PathBuf {
        self.repo
            .join(".git-paw/sessions")
            .join(format!("{}.json", self.session_name))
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
            .timeout(Duration::from_secs(60))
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

    /// `git worktree add .git-paw/worktrees/<dir> -b <branch>`, returning the
    /// worktree's path.
    fn add_worktree(&self, branch: &str, dir: &str) -> PathBuf {
        let path = self.repo.join(".git-paw/worktrees").join(dir);
        git(
            &self.repo,
            &[
                "worktree",
                "add",
                "-q",
                &path.to_string_lossy(),
                "-b",
                branch,
            ],
        );
        canon(&path)
    }

    /// Saves a receipt recording `worktrees` with `status`, and a matching
    /// discovery file.
    fn write_receipt(
        &self,
        status: SessionStatus,
        worktrees: &[(&str, &Path)],
        broker_port: Option<u16>,
    ) {
        let session = Session {
            session_name: git_paw::domain::SessionName::from_recorded(self.session_name.clone()),
            repo_path: self.repo.clone(),
            project_name: "ssr".to_string(),
            created_at: SystemTime::now() - Duration::from_secs(600),
            status,
            worktrees: worktrees
                .iter()
                .map(|(branch, path)| WorktreeEntry {
                    branch: (*branch).to_string(),
                    worktree_path: git_paw::domain::WorktreePath::new(path.to_path_buf()),
                    cli: "cat".to_string(),
                    branch_created: true,
                    base_branch: None,
                    pending_boot_prompt: None,
                    pending_entry_point: None,
                    runtime_slot: None,
                    profile: None,
                    cli_session_id: None,
                    conversation_started: None,
                    spec_id: None,
                    ..git_paw::session::test_support::worktree_entry()
                })
                .collect(),
            broker_port,
            broker_bind: broker_port.map(|_| "127.0.0.1".to_string()),
            broker_log_path: None,
            mode: SessionMode::Bare,
            dashboard_pane: None,
            layout: None,
            broker_authority: None,
            grid: None,
            orchestrator_invocations: Vec::new(),
            ..git_paw::session::test_support::session()
        };
        git_paw::session::save_session_in(&session, &self.sessions_dir()).expect("save receipt");
        let file = git_paw::session::RepoSessionFile {
            schema_version: git_paw::session::REPO_SESSION_SCHEMA_VERSION,
            session_name: self.session_name.clone(),
            agents: worktrees
                .iter()
                .enumerate()
                .map(|(i, (branch, path))| git_paw::session::RepoAgentEntry {
                    branch_id: git_paw::broker::messages::slugify_branch(branch),
                    worktree_path: path.to_path_buf(),
                    cli: "cat".to_string(),
                    pane_index: i,
                    ..git_paw::session::test_support::repo_agent_entry()
                })
                .collect(),
            orchestrator: None,
            ..git_paw::session::test_support::repo_session_file()
        };
        git_paw::session::write_repo_session_file(&self.repo, &file).expect("write discovery");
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

fn repairs(doc: &serde_json::Value) -> &Vec<serde_json::Value> {
    doc["repairs"]
        .as_array()
        .unwrap_or_else(|| panic!("--fix --json carries a repairs array: {doc}"))
}

fn repair<'a>(doc: &'a serde_json::Value, action: &str) -> &'a serde_json::Value {
    repairs(doc)
        .iter()
        .find(|r| r["action"] == action)
        .unwrap_or_else(|| panic!("no {action} repair in {doc}"))
}

fn branch_exists(repo: &Path, branch: &str) -> bool {
    !git(repo, &["branch", "--list", branch]).trim().is_empty()
}

/// Every file under `root`, with its bytes.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.insert(path.clone(), Vec::new());
                walk(&path, out);
            } else {
                out.insert(path.clone(), fs::read(&path).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, &mut out);
    out
}

/// Ages `path` past the leftover-temp-file threshold.
fn make_old(path: &Path) {
    let file = fs::File::options()
        .write(true)
        .open(path)
        .expect("open temp file");
    file.set_modified(SystemTime::now() - Duration::from_secs(3600))
        .expect("age temp file");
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

/// Spec scenarios "JSON lists repairs" and "A dead active record becomes
/// stopped" (record-level), plus the leftover temp file repair.
#[test]
fn fix_json_lists_each_repair_with_the_five_keys() {
    let fx = Fixture::new("json", false);
    let wt = fx.add_worktree("feat/one", "one");
    fx.write_receipt(SessionStatus::Active, &[("feat/one", &wt)], None);
    let temp = fx
        .sessions_dir()
        .join(format!("{}.json.999.0.tmp", fx.session_name));
    fs::write(&temp, "{}").expect("write temp file");
    make_old(&temp);
    let young = fx
        .sessions_dir()
        .join(format!("{}.json.999.1.tmp", fx.session_name));
    fs::write(&young, "{}").expect("write young temp file");

    let (_, doc) = fx.doctor_json(&["--fix"]);

    for entry in repairs(&doc) {
        for key in ["id", "action", "target", "outcome", "detail"] {
            assert!(entry.get(key).is_some(), "repair lacks {key}: {entry}");
        }
    }
    assert_eq!(repair(&doc, "mark-stopped")["outcome"], "applied", "{doc}");
    assert_eq!(repair(&doc, "mark-stopped")["id"], "session.gone");
    assert_eq!(repair(&doc, "delete-temp-file")["outcome"], "applied");
    assert_eq!(
        check(&doc, "session.gone")["status"],
        "ok",
        "re-check: {doc}"
    );
    assert_eq!(check(&doc, "session.temp-leftover")["status"], "ok");
    assert_eq!(fx.receipt().status, SessionStatus::Stopped);
    assert!(!temp.exists(), "the old temp file is deleted");
    assert!(young.exists(), "a temp file younger than 60 s is kept");
    assert!(wt.is_dir());
}

/// Spec scenarios "A hand-deleted worktree is reported" and "A missing
/// worktree entry is dropped when the session is down".
#[test]
fn a_hand_deleted_worktree_of_a_down_session_is_reported_then_dropped() {
    let fx = Fixture::new("dropdown", false);
    let gone = fx.add_worktree("feat/x", "x");
    let kept = fx.add_worktree("feat/y", "y");
    fx.write_receipt(
        SessionStatus::Stopped,
        &[("feat/x", &gone), ("feat/y", &kept)],
        None,
    );
    fs::remove_dir_all(&gone).expect("delete worktree by hand");

    let (_, doc) = fx.doctor_json(&[]);
    let missing = check(&doc, "session.worktree-missing");
    assert_eq!(missing["status"], "warn");
    let detail = missing["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("feat/x"), "{detail}");
    assert!(detail.contains(&gone.display().to_string()), "{detail}");

    let (_, fixed) = fx.doctor_json(&["--fix"]);
    assert_eq!(repair(&fixed, "drop-worktree-entry")["outcome"], "applied");
    let branches: Vec<String> = fx
        .receipt()
        .worktrees
        .iter()
        .map(|w| w.branch.clone())
        .collect();
    assert_eq!(branches, vec!["feat/y".to_string()]);
    let discovery: git_paw::session::RepoSessionFile =
        serde_json::from_str(&fs::read_to_string(fx.discovery_file()).unwrap()).unwrap();
    assert_eq!(
        discovery
            .agents
            .iter()
            .map(|a| a.branch_id.as_str())
            .collect::<Vec<_>>(),
        vec!["feat-y"]
    );
    assert!(kept.is_dir(), "the other worktree is untouched");
    assert!(
        branch_exists(&fx.repo, "feat/x"),
        "the branch is never deleted"
    );
    assert_eq!(check(&fixed, "session.worktree-missing")["status"], "ok");
}

/// Spec scenario "A missing worktree entry of a live session is kept and
/// reported".
#[test]
#[serial]
fn a_hand_deleted_worktree_of_a_live_session_is_kept_and_reported() {
    if !tmux_available() {
        return;
    }
    let fx = Fixture::new("droplive", false);
    fx.start("feat/a,feat/b");
    let target = fx
        .receipt()
        .worktrees
        .iter()
        .find(|w| w.branch == "feat/b")
        .expect("feat/b recorded")
        .worktree_path
        .as_path()
        .to_path_buf();
    git(
        &fx.repo,
        &["worktree", "remove", "--force", &target.to_string_lossy()],
    );

    let (_, doc) = fx.doctor_json(&["--fix"]);
    assert_eq!(repair(&doc, "drop-worktree-entry")["outcome"], "skipped");
    assert!(
        fx.receipt().worktrees.iter().any(|w| w.branch == "feat/b"),
        "the live session's entry is kept"
    );
    let missing = check(&doc, "session.worktree-missing");
    assert_eq!(missing["status"], "warn", "{doc}");
    let remedy = missing["remedy"].as_str().unwrap_or_default();
    assert!(
        remedy.contains("git paw stop") && remedy.contains("git paw doctor --fix"),
        "{remedy}"
    );
    let _ = fx.paw(&["stop"]);
}

/// Spec scenario "A foreign stale registration blocks the prune".
#[test]
fn a_foreign_stale_registration_blocks_the_prune() {
    let fx = Fixture::new("prune", false);
    let ours = fx.add_worktree("feat/ours", "ours");
    fx.write_receipt(SessionStatus::Stopped, &[("feat/ours", &ours)], None);
    let theirs = canon(fx.sandbox.path()).join("users-own-worktree");
    git(
        &fx.repo,
        &[
            "worktree",
            "add",
            "-q",
            &theirs.to_string_lossy(),
            "-b",
            "mine",
        ],
    );
    fs::remove_dir_all(&ours).expect("delete ours");
    fs::remove_dir_all(&theirs).expect("delete theirs");

    let (_, doc) = fx.doctor_json(&["--fix"]);

    let prune = repair(&doc, "prune-registrations");
    assert_eq!(prune["outcome"], "skipped", "{doc}");
    let listing = git(&fx.repo, &["worktree", "list", "--porcelain"]);
    assert!(
        listing.contains(&theirs.display().to_string()),
        "the user's registration is still listed:\n{listing}"
    );
    let stale = check(&doc, "session.registration-stale");
    assert_eq!(stale["status"], "warn");
    assert!(
        stale["detail"]
            .as_str()
            .unwrap_or_default()
            .contains(&ours.display().to_string()),
        "{stale}"
    );
    assert!(
        stale["remedy"]
            .as_str()
            .unwrap_or_default()
            .contains("git worktree prune"),
        "{stale}"
    );
}

/// Spec scenario "An untracked dirty worktree directory is never touched".
#[test]
fn an_untracked_dirty_worktree_directory_is_never_touched() {
    let fx = Fixture::new("untracked", false);
    let wt = fx.add_worktree("feat/rec", "rec");
    fx.write_receipt(SessionStatus::Active, &[("feat/rec", &wt)], None);
    let stray = fx.repo.join(".git-paw/worktrees/stray");
    fs::create_dir_all(stray.join("src")).expect("create stray");
    fs::write(stray.join("src/uncommitted.rs"), "fn main() {}\n").expect("write dirty file");
    fs::write(stray.join("notes.txt"), "work in progress").expect("write dirty file");
    let before = snapshot(&stray);

    let (_, doc) = fx.doctor_json(&["--fix"]);

    assert_eq!(
        snapshot(&stray),
        before,
        "the stray directory is byte-unchanged"
    );
    let untracked = check(&doc, "session.untracked-worktree");
    assert_eq!(untracked["status"], "warn", "{doc}");
    assert!(
        untracked["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("stray"),
        "{untracked}"
    );
}

/// Spec scenario "A stale discovery file is rewritten for a live session".
#[test]
#[serial]
fn a_live_sessions_deleted_discovery_file_is_rewritten() {
    if !tmux_available() {
        return;
    }
    let fx = Fixture::new("discovery", false);
    fx.start("feat/a,feat/b");
    fs::remove_file(fx.discovery_file()).expect("delete discovery file");

    let (_, before) = fx.doctor_json(&[]);
    assert_eq!(check(&before, "session.discovery-stale")["status"], "warn");

    let (_, doc) = fx.doctor_json(&["--fix"]);
    assert_eq!(repair(&doc, "rewrite-discovery")["outcome"], "applied");
    let discovery: git_paw::session::RepoSessionFile =
        serde_json::from_str(&fs::read_to_string(fx.discovery_file()).expect("rewritten"))
            .expect("parses");
    let receipt = fx.receipt();
    assert_eq!(discovery.agents.len(), receipt.worktrees.len());
    let panes = fx.panes();
    for agent in &discovery.agents {
        assert!(
            receipt
                .worktrees
                .iter()
                .any(|w| w.worktree_path == agent.worktree_path),
            "{agent:?}"
        );
        let (_, _, pane_path) = panes
            .iter()
            .find(|(i, _, _)| *i == agent.pane_index)
            .unwrap_or_else(|| panic!("no pane {} in {panes:?}", agent.pane_index));
        assert_eq!(canon(pane_path), canon(&agent.worktree_path));
    }
    assert_eq!(check(&doc, "session.discovery-stale")["status"], "ok");
    let _ = fx.paw(&["stop"]);
}

/// Spec scenario "No process is started or stopped".
#[test]
#[serial]
fn fix_starts_and_signals_nothing_for_an_unreachable_broker() {
    if !tmux_available() {
        return;
    }
    let fx = Fixture::new("broker", false);
    fx.start("feat/a");
    let port = free_port();
    let mut receipt: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fx.session_file()).unwrap()).unwrap();
    receipt["broker_port"] = port.into();
    receipt["broker_bind"] = "127.0.0.1".into();
    fs::write(fx.session_file(), receipt.to_string()).unwrap();
    let panes_before = fx.panes();
    assert!(!panes_before.is_empty());

    let (_, doc) = fx.doctor_json(&["--fix"]);

    assert_eq!(
        fx.panes(),
        panes_before,
        "surfaces and their processes unchanged"
    );
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err(),
        "no broker was started on the recorded port"
    );
    assert_eq!(fx.receipt().status, SessionStatus::Active);
    let unreachable = check(&doc, "session.broker-unreachable");
    assert_eq!(unreachable["status"], "warn", "{doc}");
    let remedy = unreachable["remedy"].as_str().unwrap_or_default();
    assert!(remedy.contains("git paw pause") && remedy.contains("git paw start"));
    assert!(
        repairs(&doc)
            .iter()
            .all(|r| r["id"] != "session.broker-unreachable"),
        "the broker drift is report-only: {doc}"
    );
    let _ = fx.paw(&["stop"]);
}

/// Serves one `GET /status` answer claiming to be another repository's
/// broker, on a fresh port, for as long as the test runs.
fn foreign_broker() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = r#"{"git_paw":true,"repo_root":"/some/other/repository\u001b[2Kspoof"}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

/// Spec scenarios "A broker serving another repository fails the check" and
/// "No session is informational".
#[test]
fn a_foreign_broker_fails_and_no_session_is_informational() {
    let fx = Fixture::new("foreign", false);

    let (_, none) = fx.doctor_json(&[]);
    let session_checks: Vec<&serde_json::Value> = none["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["group"] == "Session")
        .collect();
    assert_eq!(session_checks.len(), 1, "{none}");
    assert_eq!(session_checks[0]["status"], "ok");
    assert!(
        session_checks[0]["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("no session"),
        "{none}"
    );

    let wt = fx.add_worktree("feat/f", "f");
    fx.write_receipt(
        SessionStatus::Stopped,
        &[("feat/f", &wt)],
        Some(foreign_broker()),
    );
    let (code, doc) = fx.doctor_json(&[]);
    let foreign = check(&doc, "session.broker-foreign");
    assert_eq!(foreign["status"], "fail", "{doc}");
    assert!(
        foreign["remedy"]
            .as_str()
            .unwrap_or_default()
            .contains("[broker] port"),
        "{foreign}"
    );
    let detail = foreign["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("/some/other/repository") && !detail.contains('\u{1b}'),
        "the reported repository is shown without control characters: {detail:?}"
    );
    assert_ne!(code, 0, "a ✗ exits non-zero");
}

/// Spec scenario "Doctor does not mutate state": without `--fix`, nothing
/// under `.git-paw/`, no session file and no worktree registration changes.
#[test]
fn doctor_without_fix_is_read_only_over_a_drifted_session() {
    let fx = Fixture::new("readonly", false);
    let gone = fx.add_worktree("feat/x", "x");
    fx.write_receipt(SessionStatus::Active, &[("feat/x", &gone)], None);
    fs::remove_dir_all(&gone).expect("delete worktree");
    let temp = fx
        .sessions_dir()
        .join(format!("{}.json.1.0.tmp", fx.session_name));
    fs::write(&temp, "{}").unwrap();
    make_old(&temp);
    fs::remove_file(fx.discovery_file()).unwrap();

    let paw_before = snapshot(&fx.repo.join(".git-paw"));
    let sessions_before = snapshot(&fx.sessions_dir());
    let worktrees_before = git(&fx.repo, &["worktree", "list", "--porcelain"]);

    let _ = fx.paw(&["doctor"]);
    let (_, doc) = fx.doctor_json(&[]);
    assert_eq!(
        check(&doc, "session.gone")["status"],
        "warn",
        "drift is present: {doc}"
    );
    assert!(
        doc.get("repairs") == Some(&serde_json::Value::Null),
        "repairs is null without --fix: {doc}"
    );

    assert_eq!(snapshot(&fx.repo.join(".git-paw")), paw_before);
    assert_eq!(snapshot(&fx.sessions_dir()), sessions_before);
    assert_eq!(
        git(&fx.repo, &["worktree", "list", "--porcelain"]),
        worktrees_before
    );
}
