//! Shared test helpers for integration tests.
//!
//! Provides utilities used across multiple integration test files, such as
//! temporary git repository creation and PATH manipulation helpers.
//!
//! Each integration test binary compiles its own copy of this module via
//! `mod helpers;`. Not every binary uses every helper, so dead-code lints
//! are silenced at the module level rather than per-item.
#![allow(dead_code)]
//!
//! # tmux test isolation
//!
//! Every integration test that spawns `tmux` (directly via
//! [`std::process::Command::new("tmux")`] or transitively through a `git paw`
//! subcommand) MUST use [`tmux_test_env`] to point that subprocess at a
//! test-owned tmux socket directory. Without the helper the subprocess uses
//! the user's default tmux socket, where a test-induced server crash or
//! `kill-session` collision can destroy the live `paw-git-paw` supervisor
//! session.
//!
//! The Cargo target runner (`scripts/test-runner.sh`) already starts every
//! test process with `TMUX` removed and a private `TMUX_TMPDIR`; the helper
//! still gives each test its own server. [`setup_test_repo`] and
//! [`TmuxTestEnv::new`] call [`assert_isolated`], so a test binary run without
//! the runner fails before it spawns tmux.
//!
//! see openspec/changes/test-tmux-isolation

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

/// Shared PTY-driver harness for interactive-prompt e2e tests.
pub mod pty;

/// Low launch-readiness budget for socket-isolated e2e tests. Test launches use
/// fake CLIs (`echo`) whose panes never match a CLI-readiness marker, so the
/// gate always falls back after its per-attempt budget; a short timeout keeps
/// that fall-back fast instead of paying the production default per pane.
const TEST_READINESS_TIMEOUT_MS: &str = "120";

/// Deadline for one `git paw start` in an e2e test. A launch whose agents run
/// `echo` types each boot block into a bare shell, which takes seconds per
/// pane alone and several times that under the parallel suite. A shorter
/// deadline kills a healthy launch with SIGKILL, so it fails with nothing but
/// the deprecation warnings on stderr; [`describe_exit`] names that case.
pub const LAUNCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

/// How a finished command exited, for an assertion message: its exit code,
/// or the signal that killed it (as a test's deadline does).
#[must_use]
pub fn describe_exit(status: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt as _;
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exit code {code}"),
        (None, Some(signal)) => {
            format!("killed by signal {signal} (the test's deadline, if it was 9)")
        }
        (None, None) => "unknown exit".to_string(),
    }
}

/// A test sandbox containing a git repository.
///
/// The repo lives at `<sandbox>/repo/` so that worktrees created at
/// `../<project>-<branch>/` land inside `<sandbox>/` and are automatically
/// cleaned up when dropped.
pub struct TestRepo {
    _sandbox: TempDir,
    repo: PathBuf,
}

impl TestRepo {
    /// Returns the path to the git repository root.
    pub fn path(&self) -> &Path {
        &self.repo
    }
}

/// Per-test tmux socket isolation.
///
/// Owns a [`TempDir`] under which tmux creates its socket
/// (`<socket_dir>/tmux-<uid>/default`). Every `Command` builder that will
/// spawn tmux (directly, or transitively via a `git paw` subcommand) MUST
/// have [`TmuxTestEnv::apply`] called on it so the child process sees the
/// test-owned socket directory instead of the user's default socket.
///
/// Callers MUST keep the [`TmuxTestEnv`] alive for at least as long as the
/// tmux server it isolates — dropping the struct removes the socket
/// directory, which kills the server.
///
/// see openspec/changes/test-tmux-isolation
pub struct TmuxTestEnv {
    socket_dir: TempDir,
}

impl TmuxTestEnv {
    /// Creates a fresh tmux socket directory under [`socket_base`], after
    /// reaping the servers and children of test processes that died without
    /// running their `Drop`.
    ///
    /// The directory is named `git-paw-tmux-*` and holds an `owner.pid`
    /// marker, so a later run can tell whether its owner is still alive.
    pub fn new() -> Self {
        assert_isolated();
        reap_dead_owners();
        Self::new_in(&socket_base())
    }

    /// Creates the socket directory under `base`, panicking before any tmux
    /// process starts when its socket path would exceed [`MAX_SOCKET_PATH`].
    fn new_in(base: &Path) -> Self {
        let socket_dir = tempfile::Builder::new()
            .prefix(TMUX_DIR_PREFIX)
            .tempdir_in(base)
            .expect("create tmux socket tempdir");
        check_socket_path(socket_dir.path());
        std::fs::write(socket_dir.path().join(OWNER_MARKER), own_marker())
            .expect("write tmux socket owner marker");
        Self { socket_dir }
    }

    /// Returns the test-owned socket directory.
    ///
    /// The directory's lifetime is tied to this `TmuxTestEnv`; keep the
    /// owning value bound to a local variable.
    pub fn socket_dir(&self) -> &Path {
        self.socket_dir.path()
    }

    /// Configures `cmd` so the spawned tmux subprocess uses this test's
    /// socket directory and behaves as a standalone outer client.
    ///
    /// Sets `TMUX_TMPDIR` to [`Self::socket_dir`] and removes `TMUX` and
    /// `TMUX_PANE` from the child environment so the subprocess does not
    /// mistake itself for an inside-tmux client of an outer server, and
    /// removes `GIT_PAW_BROKER_URL` so it cannot reach a live session's broker.
    ///
    /// Callers MUST keep the [`TmuxTestEnv`] alive for at least as long as
    /// the tmux server the spawned command starts — when the helper is
    /// dropped the socket directory is removed and any live tmux server
    /// inside it dies with it.
    pub fn apply<'a>(&self, cmd: &'a mut Command) -> &'a mut Command {
        cmd.env("TMUX_TMPDIR", self.socket_dir.path())
            .env("GIT_PAW_READINESS_TIMEOUT_MS", TEST_READINESS_TIMEOUT_MS)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("GIT_PAW_BROKER_URL")
    }

    /// Variant of [`Self::apply`] for `assert_cmd::Command` (the test
    /// harness wrapper around `std::process::Command`).
    pub fn apply_assert<'a>(
        &self,
        cmd: &'a mut assert_cmd::Command,
    ) -> &'a mut assert_cmd::Command {
        cmd.env("TMUX_TMPDIR", self.socket_dir.path())
            .env("GIT_PAW_READINESS_TIMEOUT_MS", TEST_READINESS_TIMEOUT_MS)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("GIT_PAW_BROKER_URL")
    }

    /// Apply the same env mutations to the **current process** for tests
    /// that exercise in-process library code which itself spawns tmux
    /// (e.g. `git_paw::dashboard::send_reply_to_pane`).
    ///
    /// Returns a guard that restores the previous `TMUX_TMPDIR`, `TMUX`,
    /// and `TMUX_PANE` values when dropped.
    ///
    /// Callers MUST gate the test with `#[serial_test::serial]` (or
    /// otherwise serialise it) because this mutates global process state.
    /// The struct's `Drop` impl uses `std::env::set_var` /
    /// `std::env::remove_var` under the same serialisation contract.
    pub fn apply_to_process(&self) -> ProcessTmuxEnvGuard {
        ProcessTmuxEnvGuard::set(self.socket_dir.path())
    }
}

impl Drop for TmuxTestEnv {
    /// Kill the tmux server on this test's private socket when the env drops, so
    /// any panes it created — notably the `__dashboard` subprocess, which hosts
    /// the broker — are reaped instead of leaking as orphaned, idle low-CPU
    /// processes.
    ///
    /// Dropping the [`TempDir`] alone only removes the socket *file*; an
    /// already-running tmux server keeps its sessions (and their dashboard
    /// panes' controlling ptys) alive, so the dashboard never observes a
    /// hang-up and never self-exits. Explicitly `kill-server` on this env's
    /// socket closes those ptys. Scoped to `TMUX_TMPDIR = socket_dir` (with
    /// `TMUX`/`TMUX_PANE` stripped, like [`apply`](Self::apply)), so it can only
    /// affect this test's isolated server — never the user's real
    /// default-socket sessions.
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .env("TMUX_TMPDIR", self.socket_dir.path())
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .arg("kill-server")
            .output();
    }
}

/// Name prefix of every test socket directory under [`socket_base`], from a
/// [`TmuxTestEnv`] or from `scripts/test-runner.sh`.
const TMUX_DIR_PREFIX: &str = "git-paw-tmux-";

/// Longest socket path a test may use: under macOS's 104-byte and Linux's
/// 108-byte `sun_path`, with a margin.
pub const MAX_SOCKET_PATH: usize = 100;

/// Directory every test socket directory is created in: `/tmp` when it is a
/// writable directory, else [`std::env::temp_dir`]. A long `TMPDIR` or
/// `TMUX_TMPDIR` set by the caller does not lengthen socket paths.
/// `scripts/test-runner.sh` picks the same base.
pub fn socket_base() -> PathBuf {
    static BASE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BASE.get_or_init(|| {
        let tmp = Path::new("/tmp");
        if tmp.is_dir() && tempfile::tempfile_in(tmp).is_ok() {
            tmp.to_path_buf()
        } else {
            std::env::temp_dir()
        }
    })
    .clone()
}

/// Path of the default tmux socket for `TMUX_TMPDIR = dir`.
pub fn socket_path(dir: &Path) -> PathBuf {
    dir.join(format!("tmux-{}", uid().expect("read uid")))
        .join("default")
}

/// Panics, naming the path, its length and the limit, when the tmux socket
/// under `dir` would be longer than [`MAX_SOCKET_PATH`] bytes.
fn check_socket_path(dir: &Path) {
    let socket = socket_path(dir);
    let len = socket.as_os_str().len();
    assert!(
        len <= MAX_SOCKET_PATH,
        "tmux socket path {} is {len} bytes, over the {MAX_SOCKET_PATH}-byte limit",
        socket.display()
    );
}

/// Panics unless this process is isolated from the user's tmux server: `TMUX`
/// unset or empty, and `TMUX_TMPDIR` naming a test socket directory under
/// [`socket_base`]. `cargo test` runs every test binary through
/// `scripts/test-runner.sh`, which sets both.
pub fn assert_isolated() {
    let tmux = std::env::var_os("TMUX").unwrap_or_default();
    let tmpdir = std::env::var_os("TMUX_TMPDIR").map(PathBuf::from);
    let in_test_dir = tmpdir.as_deref().is_some_and(|dir| {
        dir.parent() == Some(socket_base().as_path())
            && dir
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(TMUX_DIR_PREFIX))
    });
    assert!(
        tmux.is_empty() && in_test_dir,
        "this test process is not isolated from your tmux server (TMUX={}).\n\
         Run tests with `cargo test`: the repository's test runner isolates them.\n\
         To run a test binary by hand:\n  \
         env -u TMUX -u TMUX_PANE TMUX_TMPDIR=\"$(mktemp -d /tmp/git-paw-tmux-XXXXXX)\" <binary>",
        tmux.to_string_lossy()
    );
}

/// File in a [`TmuxTestEnv`] socket directory naming the owning test process.
const OWNER_MARKER: &str = "owner.pid";

/// Directory under the temp dir holding one record per [`spawn_paw_child`]
/// child, named by the child's pid (which is also its process group id).
const CHILDREN_DIR: &str = "git-paw-test-children";

/// How long a reaped child group gets between `SIGTERM` and `SIGKILL`.
const REAP_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Start time of `pid` as `ps` prints it. `None` when `ps` cannot run (a
/// sandbox can refuse the setuid binary); `Some("")` when no such process.
///
/// A pid alone cannot identify an owner: once it exits, the pid can be reused.
fn process_start(pid: u32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // `ps -p` exits 1 for a missing pid; any other failure means it never ran.
    (out.status.success() || out.status.code() == Some(1)).then_some(text)
}

/// `"<pid>\n<start time>\n"` for this test process, written into every marker.
fn own_marker() -> String {
    static MARKER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MARKER
        .get_or_init(|| {
            let pid = std::process::id();
            format!("{pid}\n{}\n", process_start(pid).unwrap_or_default())
        })
        .clone()
}

/// Whether the owner recorded at the start of `marker` is gone: its pid no
/// longer runs, or now runs a process with a different start time. An owner
/// that cannot be checked counts as alive, so nothing is reaped on a guess.
fn owner_is_dead(marker: &str) -> bool {
    let mut lines = marker.lines();
    let (Some(pid), Some(start)) = (lines.next(), lines.next()) else {
        return false;
    };
    let Ok(pid) = pid.trim().parse::<u32>() else {
        return false;
    };
    if pid == std::process::id() {
        return false;
    }
    match process_start(pid) {
        Some(now) => now.is_empty() || (!start.is_empty() && now != start),
        None => false,
    }
}

/// Kills the tmux servers and child process groups recorded by test processes
/// that no longer exist, then removes their records.
///
/// Selection is by owner marker only, never by process name: a developer's
/// live `git-paw` session, and a concurrent test run, are never signalled.
/// The user's default tmux socket is never addressed.
fn reap_dead_owners() {
    let entries = std::fs::read_dir(socket_base());
    for entry in entries.into_iter().flatten().flatten() {
        let dir = entry.path();
        let is_socket_dir = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(TMUX_DIR_PREFIX));
        if !is_socket_dir || !owned_by_me(&dir) {
            continue;
        }
        // A directory without a marker is still being created by its owner.
        let Ok(marker) = std::fs::read_to_string(dir.join(OWNER_MARKER)) else {
            continue;
        };
        if owner_is_dead(&marker) {
            reap_socket_dir(&dir);
        }
    }

    // Under a shared /tmp another user could plant this directory or a record.
    let records_dir = std::env::temp_dir().join(CHILDREN_DIR);
    if !owned_by_me(&records_dir) {
        return;
    }
    let Ok(records) = std::fs::read_dir(&records_dir) else {
        return;
    };
    for record in records.flatten() {
        let path = record.path();
        if !owned_by_me(&path) {
            continue;
        }
        let Some(pgid) = record
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if owner_is_dead(&text) {
            // Signal only a group whose leader is provably the recorded child:
            // the same pid with the same start time. A group whose leader is
            // gone, or whose start time was never recorded, is left alone.
            let child_start = text.lines().nth(2).unwrap_or_default().trim();
            let proven = !child_start.is_empty()
                && process_start(pgid).is_some_and(|now| now == child_start);
            if proven {
                kill_group(pgid, REAP_GRACE);
            }
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Whether `path` is a real file or directory (not a symlink) owned by the
/// user running this test.
fn owned_by_me(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    let Some(uid) = uid() else {
        return false;
    };
    std::fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.uid() == uid)
}

/// The user id running this test, as `id -u` prints it.
fn uid() -> Option<u32> {
    static UID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *UID.get_or_init(|| {
        let out = Command::new("id").arg("-u").output().ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    })
}

/// Kills every tmux server under a dead owner's socket directory, then removes it.
fn reap_socket_dir(dir: &Path) {
    if let Ok(uid_dirs) = std::fs::read_dir(dir) {
        for uid_dir in uid_dirs.flatten() {
            let socket = uid_dir.path().join("default");
            if socket.exists() {
                let _ = Command::new("tmux")
                    .env_remove("TMUX")
                    .env_remove("TMUX_PANE")
                    .arg("-S")
                    .arg(&socket)
                    .arg("kill-server")
                    .output();
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Whether any process in group `pgid` is still running.
fn group_alive(pgid: u32) -> bool {
    Command::new("kill")
        .args(["-0", "--", &format!("-{pgid}")])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Sends `SIGTERM` to process group `pgid`, then `SIGKILL` if any member is
/// still running after `grace`.
fn kill_group(pgid: u32, grace: std::time::Duration) {
    let signal = |sig: &str| {
        let _ = Command::new("kill")
            .args([sig, "--", &format!("-{pgid}")])
            .stderr(std::process::Stdio::null())
            .status();
    };
    signal("-TERM");
    if !wait_until(grace, || !group_alive(pgid)) {
        signal("-KILL");
    }
}

/// A long-lived `git-paw` child started by [`spawn_paw_child`]. Dereferences
/// to its [`std::process::Child`]; dropping it kills the child's whole process
/// group and removes its record.
pub struct PawChild {
    child: std::process::Child,
    record: PathBuf,
}

impl std::ops::Deref for PawChild {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.child
    }
}

impl std::ops::DerefMut for PawChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}

impl Drop for PawChild {
    fn drop(&mut self) {
        // Once the child is reaped its pid, and so the group id, can be reused.
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", self.child.id())])
                .stderr(std::process::Stdio::null())
                .status();
            let _ = self.child.wait();
        }
        let _ = std::fs::remove_file(&self.record);
    }
}

/// Spawns a long-lived child (a `git-paw __broker`, `start --unattended` or
/// `mcp` process) in its own process group, recorded under
/// `$TMPDIR/git-paw-test-children/` with this test process as its owner.
///
/// If the test is killed before the returned [`PawChild`] drops, the next
/// [`TmuxTestEnv::new`] or `spawn_paw_child` in any run kills the group.
/// Reaping of earlier dead owners runs first.
pub fn spawn_paw_child(cmd: &mut Command) -> PawChild {
    use std::os::unix::process::CommandExt as _;

    reap_dead_owners();
    let dir = std::env::temp_dir().join(CHILDREN_DIR);
    let _ =
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&dir);
    assert!(
        owned_by_me(&dir),
        "{} must be a directory owned by this user",
        dir.display()
    );
    let child = cmd
        .process_group(0)
        .spawn()
        .unwrap_or_else(|e| panic!("spawn {}: {e}", cmd.get_program().display()));
    let record = dir.join(child.id().to_string());
    let child_start = process_start(child.id()).unwrap_or_default();
    std::fs::write(&record, format!("{}{child_start}\n", own_marker()))
        .expect("write test-child record");
    PawChild { child, record }
}

/// RAII guard returned by [`TmuxTestEnv::apply_to_process`]. Restores the
/// previous `TMUX_TMPDIR`, `TMUX`, and `TMUX_PANE` values on drop.
///
/// see openspec/changes/test-tmux-isolation
#[allow(clippy::struct_field_names)]
pub struct ProcessTmuxEnvGuard {
    previous_tmpdir: Option<OsString>,
    previous_tmux: Option<OsString>,
    previous_pane: Option<OsString>,
    previous_readiness: Option<OsString>,
}

impl ProcessTmuxEnvGuard {
    fn set(socket_dir: &Path) -> Self {
        let previous_tmpdir = std::env::var_os("TMUX_TMPDIR");
        let previous_tmux = std::env::var_os("TMUX");
        let previous_pane = std::env::var_os("TMUX_PANE");
        let previous_readiness = std::env::var_os("GIT_PAW_READINESS_TIMEOUT_MS");
        // SAFETY: callers MUST gate the test with `#[serial]` so the env
        // mutation cannot race with other threads inspecting the env.
        unsafe {
            std::env::set_var("TMUX_TMPDIR", socket_dir);
            std::env::set_var("GIT_PAW_READINESS_TIMEOUT_MS", TEST_READINESS_TIMEOUT_MS);
            std::env::remove_var("TMUX");
            std::env::remove_var("TMUX_PANE");
        }
        Self {
            previous_tmpdir,
            previous_tmux,
            previous_pane,
            previous_readiness,
        }
    }
}

impl Drop for ProcessTmuxEnvGuard {
    fn drop(&mut self) {
        // SAFETY: same as `set` — caller's `#[serial]` gate serialises env
        // mutation.
        unsafe {
            match &self.previous_tmpdir {
                Some(v) => std::env::set_var("TMUX_TMPDIR", v),
                None => std::env::remove_var("TMUX_TMPDIR"),
            }
            match &self.previous_readiness {
                Some(v) => std::env::set_var("GIT_PAW_READINESS_TIMEOUT_MS", v),
                None => std::env::remove_var("GIT_PAW_READINESS_TIMEOUT_MS"),
            }
            if let Some(v) = &self.previous_tmux {
                std::env::set_var("TMUX", v);
            }
            if let Some(v) = &self.previous_pane {
                std::env::set_var("TMUX_PANE", v);
            }
        }
    }
}

impl Default for TmuxTestEnv {
    fn default() -> Self {
        Self::new()
    }
}

/// Thin constructor wrapper so callers can write
/// `let tmux_env = helpers::tmux_test_env();`.
///
/// see openspec/changes/test-tmux-isolation
pub fn tmux_test_env() -> TmuxTestEnv {
    TmuxTestEnv::new()
}

/// Creates a temporary git repository with an initial commit.
///
/// The repo is nested inside a sandbox directory so worktrees land as siblings
/// and are cleaned up automatically.
pub fn setup_test_repo() -> TestRepo {
    assert_isolated();

    let sandbox = TempDir::new().expect("create sandbox dir");
    let repo = sandbox.path().join("repo");
    std::fs::create_dir(&repo).expect("create repo dir");

    // Force `main` as the initial branch so every test repo has the same
    // default branch name to assert against. Ubuntu CI defaults to `master`
    // unless `init.defaultBranch` is set; `git::default_branch` resolves
    // either, but the expected strings in the tests would differ.
    Command::new("git")
        .current_dir(&repo)
        .args(["init", "-b", "main"])
        .output()
        .expect("git init");

    Command::new("git")
        .current_dir(&repo)
        .args(["config", "user.email", "test@test.com"])
        .output()
        .expect("git config email");

    Command::new("git")
        .current_dir(&repo)
        .args(["config", "user.name", "Test"])
        .output()
        .expect("git config name");

    std::fs::write(repo.join("README.md"), "# test").expect("write file");

    Command::new("git")
        .current_dir(&repo)
        .args(["add", "."])
        .output()
        .expect("git add");

    Command::new("git")
        .current_dir(&repo)
        .args(["commit", "-m", "initial"])
        .output()
        .expect("git commit");

    TestRepo {
        _sandbox: sandbox,
        repo,
    }
}

/// Poll interval shared by [`wait_until`] and [`wait_for_pane_command`].
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// Polls `cond` every 50 ms until it returns `true` or `budget` passes.
/// Returns whether the condition held; it is checked once more at the deadline.
pub fn wait_until(budget: std::time::Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + budget;
    while std::time::Instant::now() < deadline {
        if cond() {
            return true;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    cond()
}

/// Waits until pane `target` on `env`'s socket runs `expected`
/// (`#{pane_current_command}`), and panics naming the pane and the last
/// command seen when `timeout` passes first.
///
/// A pane typed or launched with a stand-in such as `sleep 3600` shows a shell
/// until that shell execs the command, and liveness reads during that window
/// report the agents as exited. Call this before the first liveness read.
pub fn wait_for_pane_command(
    env: &TmuxTestEnv,
    target: &str,
    expected: &str,
    timeout: std::time::Duration,
) {
    let mut last = String::new();
    let reached = wait_until(timeout, || {
        let mut probe = Command::new("tmux");
        env.apply(&mut probe).args([
            "display-message",
            "-p",
            "-t",
            target,
            "#{pane_current_command}",
        ]);
        last = probe.output().map_or_else(
            |e| format!("<tmux failed: {e}>"),
            |o| String::from_utf8_lossy(&o.stdout).trim().to_string(),
        );
        last == expected
    });
    assert!(
        reached,
        "pane `{target}` never ran `{expected}` within {timeout:?}; last command seen: `{last}`"
    );
}

/// Agent CLI stub that prints `marker` and its arguments once, then discards
/// input. Use it instead of a shell: a shell parses the injected boot block as
/// commands, and its errors mix with the echoed text. Prepend `bin_dir` to
/// `PATH`.
pub fn write_input_sink_cli(bin_dir: &Path, name: &str, marker: &str) {
    use std::os::unix::fs::PermissionsExt;

    let script = format!("#!/bin/sh\nprintf '%s %s\\n' '{marker}' \"$*\"\nexec cat >/dev/null\n");
    let path = bin_dir.join(name);
    std::fs::write(&path, script).expect("write input-sink stub");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("chmod input-sink stub");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmux_available() -> bool {
        Command::new("tmux")
            .arg("-V")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    #[test]
    fn tmux_test_env_sets_expected_env_vars() {
        let env = tmux_test_env();
        let mut cmd = Command::new("/usr/bin/env");
        env.apply(&mut cmd);

        let output = cmd.output().expect("run /usr/bin/env");
        assert!(output.status.success(), "env should succeed");
        let stdout = String::from_utf8(output.stdout).expect("utf8");

        let expected_tmpdir = env
            .socket_dir()
            .to_str()
            .expect("socket_dir is utf8")
            .to_string();
        let tmux_tmpdir_line = stdout
            .lines()
            .find(|line| line.starts_with("TMUX_TMPDIR="))
            .unwrap_or_else(|| panic!("TMUX_TMPDIR missing from child env: {stdout}"));
        assert_eq!(
            tmux_tmpdir_line,
            format!("TMUX_TMPDIR={expected_tmpdir}"),
            "TMUX_TMPDIR should point at the helper's socket_dir"
        );

        assert!(
            !stdout.lines().any(|line| line.starts_with("TMUX=")),
            "TMUX should be removed from child env, got:\n{stdout}"
        );
        assert!(
            !stdout.lines().any(|line| line.starts_with("TMUX_PANE=")),
            "TMUX_PANE should be removed from child env, got:\n{stdout}"
        );
    }

    /// A process that runs only while the test sets up, so its marker names an
    /// owner that is gone by the time the reaper looks.
    fn dead_owner_marker() -> String {
        let mut owner = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("spawn owner");
        let marker = format!(
            "{}\n{}\n",
            owner.id(),
            process_start(owner.id()).expect("ps runs")
        );
        owner.kill().expect("kill owner");
        owner.wait().expect("reap owner");
        marker
    }

    /// A leaked socket directory owned by `marker`, with a tmux server running
    /// one pane. Returns the directory, the socket and the pane's pid.
    fn leaked_tmux_server(marker: &str, tag: &str) -> (PathBuf, PathBuf, u32) {
        let dir = socket_base().join(format!("{TMUX_DIR_PREFIX}{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tmux-test")).expect("create socket dir");
        let socket = dir.join("tmux-test").join("default");
        let tmux = |args: &[&str]| {
            Command::new("tmux")
                .env_remove("TMUX")
                .env_remove("TMUX_PANE")
                .arg("-S")
                .arg(&socket)
                .args(args)
                .output()
                .expect("run tmux")
        };
        assert!(
            tmux(&["new-session", "-d", "-s", "leaked", "sleep", "600"])
                .status
                .success(),
            "start the leaked server"
        );
        let pane_pid = String::from_utf8_lossy(
            &tmux(&["display-message", "-p", "-t", "leaked", "#{pane_pid}"]).stdout,
        )
        .trim()
        .parse()
        .expect("pane pid");
        // Written last: any reaper running in parallel skips a directory
        // without a marker, so it cannot tear the server down mid-setup.
        std::fs::write(dir.join(OWNER_MARKER), marker).expect("write marker");
        (dir, socket, pane_pid)
    }

    fn server_alive(socket: &Path) -> bool {
        Command::new("tmux")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .arg("-S")
            .arg(socket)
            .arg("has-session")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    #[test]
    fn an_over_long_socket_path_fails_before_tmux_starts() {
        let sandbox = TempDir::new_in(socket_base()).expect("create sandbox");
        let base = sandbox.path().join("d".repeat(MAX_SOCKET_PATH));
        std::fs::create_dir(&base).expect("create long base");

        let Err(panic) = std::panic::catch_unwind(|| TmuxTestEnv::new_in(&base)) else {
            panic!("an over-long socket path must panic");
        };
        let msg = panic
            .downcast_ref::<String>()
            .expect("panic message is a String");

        assert!(
            msg.contains(base.to_str().expect("utf8 base")),
            "the message names the path: {msg}"
        );
        assert!(
            msg.contains(" bytes, over the 100-byte limit"),
            "the message names the length and the limit: {msg}"
        );
        assert_eq!(
            std::fs::read_dir(&base).expect("read long base").count(),
            0,
            "nothing, and so no tmux socket, is left under the long base"
        );
    }

    #[test]
    fn a_dead_owners_tmux_server_is_reaped() {
        if !tmux_available() {
            eprintln!("skipping: tmux not available");
            return;
        }
        let (dir, socket, pane_pid) = leaked_tmux_server(&dead_owner_marker(), "dead");

        let _env = TmuxTestEnv::new();

        assert!(
            !server_alive(&socket),
            "the dead owner's server must be killed"
        );
        assert!(!dir.exists(), "the dead owner's socket dir must be removed");
        assert!(
            wait_until(std::time::Duration::from_secs(5), || {
                process_start(pane_pid).is_some_and(|s| s.is_empty())
            }),
            "the dead owner's pane process must exit"
        );
    }

    #[test]
    fn a_dead_owners_child_is_reaped() {
        use std::os::unix::process::CommandExt as _;

        let mut orphan = Command::new("sleep")
            .arg("600")
            .process_group(0)
            .spawn()
            .expect("spawn orphan");
        let dir = std::env::temp_dir().join(CHILDREN_DIR);
        std::fs::create_dir_all(&dir).expect("create test-children dir");
        let record = dir.join(orphan.id().to_string());
        let orphan_start = process_start(orphan.id()).expect("ps runs");
        std::fs::write(&record, format!("{}{orphan_start}\n", dead_owner_marker()))
            .expect("write record");

        drop(spawn_paw_child(&mut Command::new("true")));

        let exited = wait_until(std::time::Duration::from_secs(5), || {
            orphan.try_wait().ok().flatten().is_some()
        });
        if !exited {
            let _ = orphan.kill();
            let _ = orphan.wait();
        }
        assert!(exited, "the dead owner's child must be killed");
        assert!(!record.exists(), "the dead owner's record must be removed");
    }

    #[test]
    fn a_dead_owners_child_without_a_recorded_start_is_left_alone() {
        use std::os::unix::process::CommandExt as _;

        let mut orphan = Command::new("sleep")
            .arg("600")
            .process_group(0)
            .spawn()
            .expect("spawn orphan");
        let dir = std::env::temp_dir().join(CHILDREN_DIR);
        std::fs::create_dir_all(&dir).expect("create test-children dir");
        let record = dir.join(orphan.id().to_string());
        std::fs::write(&record, format!("{}\n", dead_owner_marker())).expect("write record");

        drop(spawn_paw_child(&mut Command::new("true")));

        let alive = matches!(orphan.try_wait(), Ok(None));
        let _ = orphan.kill();
        let _ = orphan.wait();
        let _ = std::fs::remove_file(&record);
        assert!(
            alive,
            "a group the reaper cannot prove it started must not be signalled"
        );
    }

    #[test]
    fn a_live_owners_tmux_server_is_left_alone() {
        if !tmux_available() {
            eprintln!("skipping: tmux not available");
            return;
        }
        let mut owner = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("spawn owner");
        let marker = format!(
            "{}\n{}\n",
            owner.id(),
            process_start(owner.id()).expect("ps runs")
        );
        let (dir, socket, _) = leaked_tmux_server(&marker, "live");

        let _env = TmuxTestEnv::new();
        let alive = server_alive(&socket);

        let _ = Command::new("tmux")
            .arg("-S")
            .arg(&socket)
            .arg("kill-server")
            .output();
        let _ = std::fs::remove_dir_all(&dir);
        let _ = owner.kill();
        let _ = owner.wait();
        assert!(alive, "a live owner's server must not be signalled");
    }
}
