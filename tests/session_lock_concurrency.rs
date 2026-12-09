//! Cross-process tests for the per-session lock (`session-state`) and the
//! add/remove lock order (`git-add-remove-branch`).
//!
//! Every test runs against an isolated `HOME` (and no `XDG_DATA_HOME`), so the
//! session files live in a temp dir. The second process is either the
//! `git-paw` binary or this test binary re-run as a helper (see
//! [`child_helper`]), which drives the library's `SessionStore` directly.

mod helpers;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use git_paw::session::store::{LOCK_TIMEOUT, SessionStore};
use git_paw::session::{
    RepoAgentEntry, RepoSessionFile, Session, SessionStatus, WorktreeEntry, load_session_from,
    read_repo_session_file, save_session_in, write_repo_session_file,
};
use tempfile::TempDir;

const HELPER_MODE: &str = "GIT_PAW_LOCK_TEST_HELPER";
const HELPER_DIR: &str = "GIT_PAW_LOCK_TEST_DIR";
const HELPER_NAME: &str = "GIT_PAW_LOCK_TEST_SESSION";
const HELPER_REPO: &str = "GIT_PAW_LOCK_TEST_REPO";
const LOCKED_MARKER: &str = "HELPER-LOCKED";
const ROUNDS: usize = 40;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn sessions_dir_for_home(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    }
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn init_git_repo(dir: &Path) {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("git command");
        assert!(out.status.success(), "git {args:?} failed");
    };
    run(&["init", "-q"]);
    run(&["config", "user.email", "t@e.st"]);
    run(&["config", "user.name", "Test"]);
    fs::write(dir.join("README.md"), "x").expect("write readme");
    run(&["add", "."]);
    run(&["commit", "-q", "-m", "init"]);
}

fn session(name: &str, repo: &Path, worktrees: Vec<WorktreeEntry>) -> Session {
    let mut s: Session = git_paw::session::wire::decode_value(serde_json::json!({
        "session_name": name,
        "repo_path": repo,
        "project_name": "lock-test",
        "created_at": "2024-03-23T13:20:00Z",
        "status": "active",
        "worktrees": [],
        "layout": "grid",
    }))
    .expect("a minimal session parses");
    s.worktrees = worktrees;
    s
}

fn worktree(branch: &str, path: &Path) -> WorktreeEntry {
    WorktreeEntry {
        branch: branch.to_string(),
        worktree_path: git_paw::domain::WorktreePath::new(path.to_path_buf()),
        cli: "claude".to_string(),
        branch_created: false,
        base_branch: None,
        pending_boot_prompt: None,
        pending_entry_point: None,
        runtime_slot: None,
        profile: None,
        cli_session_id: None,
        conversation_started: None,
        spec_id: None,
        ..git_paw::session::test_support::worktree_entry()
    }
}

/// A seeded session in an isolated `HOME`.
struct Fixture {
    home: TempDir,
    repo: TempDir,
    name: String,
}

impl Fixture {
    fn new(tag: &str, worktrees: &[&str]) -> Self {
        let home = TempDir::new().expect("home");
        let repo = TempDir::new().expect("repo");
        init_git_repo(repo.path());
        let name = format!("paw-lock-{tag}-{}", std::process::id());
        let fixture = Self { home, repo, name };
        let entries = worktrees
            .iter()
            .map(|b| worktree(b, &fixture.repo_path().join(b.replace('/', "-"))))
            .collect();
        let dir = fixture.sessions_dir();
        fs::create_dir_all(&dir).expect("sessions dir");
        save_session_in(&session(&fixture.name, &fixture.repo_path(), entries), &dir)
            .expect("seed session");
        fixture
    }

    fn sessions_dir(&self) -> PathBuf {
        sessions_dir_for_home(self.home.path())
    }

    fn repo_path(&self) -> PathBuf {
        canon(self.repo.path())
    }

    fn load(&self) -> Session {
        load_session_from(
            &git_paw::domain::SessionName::from_recorded(self.name.clone()),
            &self.sessions_dir(),
        )
        .expect("load")
        .expect("session exists")
    }

    fn store(&self) -> SessionStore {
        SessionStore::in_dir(self.sessions_dir())
    }

    /// Re-runs this test binary as a helper process in `mode`.
    fn helper(&self, mode: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().expect("test binary"));
        cmd.args(["--exact", "child_helper", "--nocapture", "--test-threads=1"])
            .env(HELPER_MODE, mode)
            .env(HELPER_DIR, self.sessions_dir())
            .env(HELPER_NAME, &self.name)
            .env(HELPER_REPO, self.repo_path());
        cmd
    }

    /// Starts a helper that takes the session lock and holds it until killed,
    /// returning once the lock is held.
    fn spawn_lock_holder(&self) -> Child {
        let mut child = self
            .helper("hold")
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn holder");
        let stdout = child.stdout.take().expect("holder stdout");
        let locked = BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
            .any(|line| line.contains(LOCKED_MARKER));
        assert!(locked, "the holder must report that it holds the lock");
        child
    }
}

/// The `git-paw` binary pointed at `fixture`'s `HOME` and repo.
fn git_paw(fixture: &Fixture, tmux: &helpers::TmuxTestEnv) -> Command {
    let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("git-paw"));
    cmd.current_dir(fixture.repo.path())
        .env("HOME", fixture.home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME");
    tmux.apply(&mut cmd);
    cmd
}

fn kill(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn leftover_temp_files(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "tmp"))
        .collect()
}

fn discovery_agents(repo: &Path, name: &str) -> Vec<RepoAgentEntry> {
    read_repo_session_file(
        repo,
        &git_paw::domain::SessionName::from_recorded(name.to_string()),
    )
    .expect("read discovery file")
    .map(|f| f.agents)
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Helper process
// ---------------------------------------------------------------------------

/// Entry point for the helper processes the tests spawn; a no-op in a normal
/// test run, where the helper env var is unset.
#[test]
fn child_helper() {
    let Ok(mode) = std::env::var(HELPER_MODE) else {
        return;
    };
    let dir = PathBuf::from(std::env::var(HELPER_DIR).expect("dir"));
    let name = std::env::var(HELPER_NAME).expect("name");
    let repo = PathBuf::from(std::env::var(HELPER_REPO).expect("repo"));
    let store = SessionStore::in_dir(&dir);

    match mode.as_str() {
        "hold" => {
            let _lock = store
                .lock(&git_paw::domain::SessionName::from_recorded(name.clone()))
                .expect("take the lock");
            println!("{LOCKED_MARKER}");
            std::thread::sleep(Duration::from_secs(600));
        }
        "add-worktrees" => {
            for i in 0..ROUNDS {
                store
                    .update(
                        &git_paw::domain::SessionName::from_recorded(name.clone()),
                        |s| {
                            s.worktrees.push(worktree(
                                &format!("feat/a-{i}"),
                                &repo.join(format!("a-{i}")),
                            ));
                            Ok(())
                        },
                    )
                    .expect("add a worktree");
            }
        }
        "flip-status" => {
            // An odd number of flips from `Active` ends on `Paused`.
            for i in 0..=ROUNDS {
                store
                    .update(
                        &git_paw::domain::SessionName::from_recorded(name.clone()),
                        |s| {
                            s.status = if i % 2 == 0 {
                                SessionStatus::Paused
                            } else {
                                SessionStatus::Active
                            };
                            Ok(())
                        },
                    )
                    .expect("flip the status");
            }
        }
        "save" => {
            let s = load_session_from(
                &git_paw::domain::SessionName::from_recorded(name.clone()),
                &dir,
            )
            .unwrap()
            .unwrap();
            for _ in 0..ROUNDS {
                save_session_in(&s, &dir).expect("save");
            }
        }
        "discovery-add" | "discovery-churn" => {
            for i in 0..ROUNDS {
                let branch = format!("feat/{mode}-{i}");
                let path = repo.join(format!("{mode}-{i}"));
                rewrite_with_discovery(&store, &name, &repo, |s| {
                    s.worktrees.push(worktree(&branch, &path));
                });
                if mode == "discovery-churn" {
                    rewrite_with_discovery(&store, &name, &repo, |s| {
                        s.worktrees.retain(|w| w.branch != branch);
                    });
                }
            }
        }
        other => panic!("unknown helper mode {other}"),
    }
}

/// Applies `mutate` and rewrites the discovery file from the saved state, as
/// `add` and `remove` do.
fn rewrite_with_discovery(
    store: &SessionStore,
    name: &str,
    repo: &Path,
    mutate: impl FnOnce(&mut Session),
) {
    store
        .update_then(
            &git_paw::domain::SessionName::from_recorded(name.to_string()),
            |s| {
                mutate(s);
                Ok(())
            },
            |saved| {
                let agents = saved
                    .worktrees
                    .iter()
                    .enumerate()
                    .map(|(idx, wt)| RepoAgentEntry {
                        branch_id: wt.branch.replace('/', "-"),
                        worktree_path: wt.worktree_path.as_path().to_path_buf(),
                        cli: wt.cli.clone(),
                        pane_index: idx,
                        ..git_paw::session::test_support::repo_agent_entry()
                    })
                    .collect();
                let file = RepoSessionFile {
                    schema_version: git_paw::session::REPO_SESSION_SCHEMA_VERSION,
                    session_name: saved.session_name.to_string(),
                    agents,
                    orchestrator: None,
                    ..git_paw::session::test_support::repo_session_file()
                };
                write_repo_session_file(repo, &file).expect("write discovery file");
            },
        )
        .expect("mutate with discovery");
}

fn run_helpers_concurrently(fixture: &Fixture, modes: &[&str]) {
    let children: Vec<Child> = modes
        .iter()
        .map(|mode| {
            fixture
                .helper(mode)
                .stdout(Stdio::null())
                .spawn()
                .expect("spawn helper")
        })
        .collect();
    for mut child in children {
        assert!(child.wait().expect("wait").success(), "a helper failed");
    }
}

// ---------------------------------------------------------------------------
// Session lock
// ---------------------------------------------------------------------------

/// Scenario "Concurrent read-modify-writes lose no update".
#[test]
fn concurrent_read_modify_writes_from_two_processes_lose_no_update() {
    let fixture = Fixture::new("rmw", &[]);

    run_helpers_concurrently(&fixture, &["add-worktrees", "flip-status"]);

    let saved = fixture.load();
    assert_eq!(
        saved.worktrees.len(),
        ROUNDS,
        "every worktree the first process added must survive the second's status flips"
    );
    assert_eq!(
        saved.status,
        SessionStatus::Paused,
        "the second process's last status must survive the first's appends"
    );
}

/// Scenario "A killed lock holder does not block the next writer".
#[test]
fn a_sigkilled_lock_holder_does_not_block_the_next_update() {
    let fixture = Fixture::new("killed", &[]);
    let holder = fixture.spawn_lock_holder();
    kill(holder);

    fixture
        .store()
        .with_lock_timeout(Duration::from_secs(2))
        .update(
            &git_paw::domain::SessionName::from_recorded(fixture.name.clone()),
            |s| {
                s.status = SessionStatus::Paused;
                Ok(())
            },
        )
        .expect("the lock of a killed holder is released by the OS");
    assert_eq!(fixture.load().status, SessionStatus::Paused);
}

/// Scenario "Readers are not blocked by a writer".
#[test]
fn status_completes_while_another_process_holds_the_session_lock() {
    let fixture = Fixture::new("reader", &[]);
    let tmux = helpers::tmux_test_env();
    let holder = fixture.spawn_lock_holder();

    let started = Instant::now();
    let out = git_paw(&fixture, &tmux)
        .args(["status", "--json"])
        .output()
        .expect("run status");
    let elapsed = started.elapsed();
    kill(holder);

    assert!(
        out.status.success(),
        "status must succeed while the lock is held: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(&fixture.name),
        "status must read the complete session file"
    );
    assert!(
        elapsed < LOCK_TIMEOUT / 2,
        "status must not wait for the lock (took {elapsed:?})"
    );
}

/// Scenario "A held lock times out with an actionable error".
#[test]
fn pause_fails_naming_the_session_and_lock_file_when_the_lock_stays_held() {
    let fixture = Fixture::new("timeout", &["feat/x"]);
    let tmux = helpers::tmux_test_env();
    let mut new_session = Command::new("tmux");
    new_session
        .args([
            "new-session",
            "-d",
            "-s",
            &fixture.name,
            "-x",
            "200",
            "-y",
            "50",
        ])
        // git-paw-test: stand-in-without-liveness-read — the pane only has to
        // exist; the test times out on the session lock before any liveness read.
        .args(["-c", fixture.repo_path().to_str().unwrap(), "sleep 600"]);
    tmux.apply(&mut new_session);
    assert!(
        new_session.status().expect("tmux").success(),
        "tmux new-session must succeed"
    );
    let before = fs::read(
        fixture
            .sessions_dir()
            .join(format!("{}.json", fixture.name)),
    )
    .expect("read session file");
    let holder = fixture.spawn_lock_holder();

    let started = Instant::now();
    let out = git_paw(&fixture, &tmux)
        .arg("pause")
        .output()
        .expect("pause");
    let elapsed = started.elapsed();
    kill(holder);
    let mut kill_session = Command::new("tmux");
    kill_session.args(["kill-server"]);
    tmux.apply(&mut kill_session);
    let _ = kill_session.status();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "pause must fail while the lock is held"
    );
    assert!(
        elapsed >= LOCK_TIMEOUT.saturating_sub(Duration::from_secs(1)),
        "pause must wait for the bounded timeout first (took {elapsed:?})"
    );
    assert!(
        stderr.contains(&fixture.name),
        "error must name the session: {stderr}"
    );
    let lock_path = fixture
        .store()
        .lock_path(&git_paw::domain::SessionName::from_recorded(
            fixture.name.clone(),
        ));
    assert!(
        stderr.contains(&lock_path.display().to_string()),
        "error must name the lock file {}: {stderr}",
        lock_path.display()
    );
    let after = fs::read(
        fixture
            .sessions_dir()
            .join(format!("{}.json", fixture.name)),
    )
    .expect("read session file");
    assert_eq!(before, after, "the session file must be unchanged");
}

/// Scenario "Concurrent writers never share a temporary file".
#[test]
fn concurrent_saves_from_two_processes_leave_one_complete_file_and_no_temp_file() {
    let fixture = Fixture::new("saves", &["feat/x"]);

    run_helpers_concurrently(&fixture, &["save", "save"]);

    assert_eq!(fixture.load().worktrees.len(), 1, "the file parses whole");
    assert!(
        leftover_temp_files(&fixture.sessions_dir()).is_empty(),
        "no temporary file may remain"
    );
}

/// Scenario "Discovery file and session file agree after concurrent mutations".
#[test]
fn discovery_file_matches_the_session_file_after_concurrent_mutations() {
    let fixture = Fixture::new("discovery", &[]);

    run_helpers_concurrently(&fixture, &["discovery-add", "discovery-churn"]);

    let saved = fixture.load();
    let agents = discovery_agents(&fixture.repo_path(), &fixture.name);
    let session_paths: Vec<&Path> = saved
        .worktrees
        .iter()
        .map(|w| w.worktree_path.as_path())
        .collect();
    let discovery_paths: Vec<&Path> = agents.iter().map(|a| a.worktree_path.as_path()).collect();
    assert_eq!(saved.worktrees.len(), ROUNDS, "only the churned entries go");
    assert_eq!(
        discovery_paths, session_paths,
        "the discovery file must list exactly the session file's worktrees"
    );
}

// ---------------------------------------------------------------------------
// add/remove
// ---------------------------------------------------------------------------

/// Scenario "A pause made before remove takes its lock is preserved": the
/// test holds the session lock as a barrier, so `remove` reads the session and
/// then waits; a pause is recorded meanwhile, and `remove` must keep it.
#[test]
fn remove_preserves_a_pause_recorded_while_it_waits() {
    let fixture = Fixture::new("remove", &["feat/x", "feat/y"]);
    let tmux = helpers::tmux_test_env();
    let store = fixture.store();
    let barrier = store
        .lock(&git_paw::domain::SessionName::from_recorded(
            fixture.name.clone(),
        ))
        .expect("take the barrier");

    // Once `remove` holds the add/remove lock it has read the session (the
    // read follows the lock at once) and is heading for the barrier. The only
    // probe for that lock is taking it, and `remove` gives up at once if it
    // finds the lock held, so a probe that lands on its attempt makes it exit
    // with "in progress". The probes are spaced to make that rare, and when it
    // happens `remove` is started again. The budget covers the binary's
    // start-up on a loaded machine.
    let spawn_remove = || {
        git_paw(&fixture, &tmux)
            .args(["remove", "feat/x", "--keep-worktree"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn remove")
    };
    let mut remove = spawn_remove();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if remove.try_wait().expect("poll remove").is_some() {
            let out = remove.wait_with_output().expect("remove output");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                stderr.contains("operation is in progress"),
                "remove exited before the barrier was released: {stderr}"
            );
            remove = spawn_remove();
        } else if git_paw::lock::SessionLock::acquire(&fixture.repo_path()).is_err() {
            break;
        }
        assert!(Instant::now() < deadline, "remove never took its lock");
        std::thread::sleep(Duration::from_millis(10));
    }

    // The pause lands while `remove` is past its read: written by the holder
    // of the session lock, exactly as `git paw pause` would.
    let mut paused = fixture.load();
    paused.status = SessionStatus::Paused;
    save_session_in(&paused, &fixture.sessions_dir()).expect("record the pause");
    drop(barrier);

    let out = remove.wait_with_output().expect("remove");
    assert!(
        out.status.success(),
        "remove must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let saved = fixture.load();
    assert_eq!(
        saved.status,
        SessionStatus::Paused,
        "the pause must survive"
    );
    let branches: Vec<&str> = saved.worktrees.iter().map(|w| w.branch.as_str()).collect();
    assert_eq!(branches, ["feat/y"], "feat/x must be gone");
}

/// Scenario "A crashed add does not block the next one": the add/remove lock
/// of a killed (`SIGKILL`) holder is released by the OS.
#[test]
fn add_remove_lock_of_a_sigkilled_holder_is_released() {
    let repo = TempDir::new().expect("repo");
    let mut cmd = Command::new(std::env::current_exe().expect("test binary"));
    cmd.args([
        "--exact",
        "add_remove_lock_holder",
        "--nocapture",
        "--test-threads=1",
    ])
    .env(HELPER_REPO, repo.path())
    .stdout(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn holder");
    let stdout = child.stdout.take().expect("stdout");
    assert!(
        BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
            .any(|l| l.contains(LOCKED_MARKER)),
        "the holder must report that it holds the lock"
    );

    let err = git_paw::lock::SessionLock::acquire(repo.path())
        .expect_err("a live holder blocks a second acquire");
    assert!(err.to_string().contains(".add-remove.lock"), "{err}");

    kill(child);
    git_paw::lock::SessionLock::acquire(repo.path())
        .expect("the lock of a killed holder is released without removing any file");
    assert!(
        git_paw::lock::lock_path(repo.path()).exists(),
        "the lock file persists"
    );
}

/// Helper for [`add_remove_lock_of_a_sigkilled_holder_is_released`]; a no-op
/// unless run as that test's child.
#[test]
fn add_remove_lock_holder() {
    if std::env::var_os(HELPER_MODE).is_some() {
        return;
    }
    let Some(repo) = std::env::var_os(HELPER_REPO) else {
        return;
    };
    let _lock = git_paw::lock::SessionLock::acquire(Path::new(&repo)).expect("acquire");
    println!("{LOCKED_MARKER}");
    std::thread::sleep(Duration::from_secs(600));
}
