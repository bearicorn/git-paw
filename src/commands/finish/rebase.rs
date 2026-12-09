//! The queue's mechanical rebase (`git paw finish --rebase`): rebase a
//! provably disjoint branch onto the target, re-test it in its worktree, and
//! fast-forward the target to exactly the tested tip — or put the branch back
//! where it was.
//!
//! From the moment the rebase starts until the target has moved, every way
//! out other than a landed fast-forward restores the branch: a failed rebase
//! or test, a target or branch that moved during the test run, a failed
//! fast-forward, a panic, and SIGINT, SIGTERM or SIGHUP once the entry
//! layer has installed [`guard_interrupts`]. The window is one [`InFlight`] record behind a
//! lock, so an interrupt and the main thread never restore at once. A run
//! killed outright (SIGKILL) cannot restore itself, so the pre-rebase tip is
//! printed before anything is rewritten.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once};
use std::time::Duration;

use crate::command_runner::{ChildState, CommandRunner, SpawnSpec};
use crate::error::PawError;
use crate::git::{self, MergeTree};
use crate::supervisor::claim::{PaneClaim, claim_idle_surface};
use crate::terminal::TerminalBackend;

use super::plan::{
    IntegrationPlan, RebaseFacts, RebasePlan, TaskFileVersions, decide_integration, decide_rebase,
    overlapping_paths, resolve_checkbox_conflict, without_checkbox_only_task_files,
};
use super::{Checkout, Env, Output, RUNNER, Stopped, fast_forward, observe_integration};

/// How long the test command may run on a rebased branch before it is killed
/// and the branch restored, so a hung test cannot hold the agent's surface
/// forever.
pub(super) const TEST_TIMEOUT: Duration = Duration::from_mins(30);

/// The start of the skip reason recorded for a branch the queue rebased and
/// could not put back. Such a branch gets no rebase directive.
pub(super) const UNRESTORED: &str = "rebased but not restored";

/// What the mechanical rebase did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Rebased {
    /// Rebased, re-tested and fast-forwarded into the target.
    Integrated,
    /// Not integrated; the branch is untouched or back at its pre-rebase tip.
    Skipped(String),
}

/// The rebase in flight: what restoring it needs.
struct InFlight {
    worktree: PathBuf,
    branch: String,
    before: String,
    /// The rebased tip, once the rebase succeeded.
    after: Option<String>,
    /// The test command's process group while it runs.
    test_group: Option<u32>,
}

impl InFlight {
    /// Kills a running test command's group, then restores the branch.
    fn restore(&self) -> Result<(), PawError> {
        if let Some(pgid) = self.test_group {
            let _ = RUNNER.run("kill", &["-KILL", "--", &format!("-{pgid}")]);
        }
        let after = self.after.as_deref().unwrap_or(&self.before);
        git::restore_branch_tip_with(&RUNNER, &self.worktree, &self.branch, &self.before, after)
    }
}

/// The one rebase in flight in this process, if any.
static IN_FLIGHT: Mutex<Option<InFlight>> = Mutex::new(None);

/// Holds the in-flight lock. While it is held an interrupt waits, so a
/// restore or a fast-forward is never cut short by one.
fn in_flight() -> MutexGuard<'static, Option<InFlight>> {
    IN_FLIGHT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Restores the in-flight branch, if one is still recorded, and clears it.
fn restore_in_flight() -> Result<(), PawError> {
    match in_flight().take() {
        Some(state) => state.restore(),
        None => Ok(()),
    }
}

/// Restores the in-flight rebase if dropped while one is recorded — the path
/// a panic takes.
struct PanicRestore;

impl Drop for PanicRestore {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = restore_in_flight();
        }
    }
}

/// Installs, once per process, a handler that on SIGINT, SIGTERM or SIGHUP
/// kills a running test command's process group, restores the in-flight
/// branch, reports it as a warning through `out` and exits `128 +` the
/// signal number (130, 143, 129). Once installed it also stands in for the
/// default action, so it always exits. The entry layer installs it before
/// a `--rebase` run; without it an interrupt leaves the branch rebased.
pub fn guard_interrupts(mut out: Box<dyn Output + Send>) {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(move || {
        std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            let received = runtime.block_on(async {
                use tokio::signal::unix::{SignalKind, signal};
                let (Ok(mut int), Ok(mut term), Ok(mut hup)) = (
                    signal(SignalKind::interrupt()),
                    signal(SignalKind::terminate()),
                    signal(SignalKind::hangup()),
                ) else {
                    return None;
                };
                tokio::select! {
                    _ = int.recv() => Some(2),
                    _ = term.recv() => Some(15),
                    _ = hup.recv() => Some(1),
                }
            });
            if let Some(signo) = received {
                let mut held = in_flight();
                if let Some(state) = held.take() {
                    match state.restore() {
                        Ok(()) => out.warn(&format!(
                            "interrupted: restored '{}' to {}",
                            state.branch, state.before
                        )),
                        Err(e) => out.warn(&format!("interrupted: {e}")),
                    }
                }
                std::process::exit(128 + signo);
            }
        });
    });
}

/// Rebases `branch` onto the target when it is provably disjoint, re-tests
/// it, and integrates exactly the tested tip.
///
/// # Errors
/// A git failure observing the branch, an integration error (the branch is
/// restored first), or a branch that could not be restored — then
/// [`Stopped::partial`] carries the reason the report records for it.
pub(super) fn rebase_and_integrate<B: TerminalBackend>(
    env: &Env<'_, B>,
    branch: &str,
    checkout: Option<&Checkout>,
    out: &mut dyn Output,
) -> Result<Rebased, Stopped> {
    let repo_root = env.repo_root.as_path();
    let target = env.target.as_str();
    let base = git::merge_base_with(&RUNNER, repo_root, target, branch)?;
    let branch_paths = git::changed_paths_since_with(&RUNNER, repo_root, &base, branch)?;
    let target_paths = git::changed_paths_since_with(&RUNNER, repo_root, &base, target)?;
    let conflicts = match git::merge_tree_with(&RUNNER, repo_root, target, branch)? {
        MergeTree::Conflict(paths) => paths,
        MergeTree::Clean(_) => Vec::new(),
    };
    // Unfiltered: a reset on the restore path would discard any tracked
    // change, git-paw's own managed files included.
    let dirty = match checkout {
        Some(c) => !git::tracked_changes_with(&RUNNER, &c.facts.path)?.is_empty(),
        None => false,
    };
    // Held from here through the rebase, the test run and the integration.
    let claim = match checkout.map(|c| surface_state(env, c.entry.as_ref(), out)) {
        Some(SurfaceState::Live(surface)) => claim_live(env, &surface),
        Some(SurfaceState::Unreadable) => Err(()),
        Some(SurfaceState::NotLive) | None => Ok(None),
    };
    // A `tasks.md` each side changed only by ticking boxes does not block
    // the rebase; its expected content is checked after the rebase.
    let versions = |path: &str| {
        let at = |rev: &str| git::file_at_with(&RUNNER, repo_root, rev, path);
        Some(TaskFileVersions {
            base: at(&base)?,
            branch: at(&format!("refs/heads/{branch}"))?,
            target: at(&format!("refs/heads/{target}"))?,
        })
    };
    let shared = without_checkbox_only_task_files(
        &overlapping_paths(&branch_paths, &target_paths),
        &conflicts,
        &versions,
    );
    let facts = RebaseFacts {
        overlap: shared.overlap,
        conflicts: shared.conflicts,
        has_worktree: checkout.is_some(),
        dirty,
        agent_busy: claim.is_err(),
        test_command: env.test_command.is_some(),
        published: git::is_published_with(&RUNNER, repo_root, branch, &base)?,
    };
    let (RebasePlan::Rebase, Some(checkout), Some(test_command), Ok(claim)) =
        (decide_rebase(&facts), checkout, &env.test_command, claim)
    else {
        return Ok(Rebased::Skipped(match decide_rebase(&facts) {
            RebasePlan::Skip(skip) => skip.reason(),
            RebasePlan::Rebase => "agent busy".to_string(),
        }));
    };

    let worktree = checkout.facts.path.as_path();
    let before = git::branch_tip(repo_root, branch)?;
    out.line(&format!(
        "Rebasing '{branch}' onto '{target}' and re-running the tests (pre-rebase tip {before}; \
         Ctrl-C restores it; if this run is killed outright, undo with \
         `git -C {wt} rebase --abort` and `git -C {wt} reset --hard {before}`).",
        wt = worktree.display()
    ));
    *in_flight() = Some(InFlight {
        worktree: worktree.to_path_buf(),
        branch: branch.to_string(),
        before: before.clone(),
        after: None,
        test_group: None,
    });
    let exempt = shared.exempt;
    let work = |out: &mut dyn Output| land(env, branch, worktree, test_command, &exempt, out);
    let result = match &claim {
        Some(claim) => claim.hold_while(|| work(out)),
        None => work(out),
    };
    // Every path above has restored or integrated; never leave it armed.
    *in_flight() = None;
    result
}

/// Rebases the branch in `worktree`, re-tests it and fast-forwards the
/// target to the tested tip, restoring the branch on every other way out.
/// Each `(path, content)` in `exempt` is a checkbox-only task file the
/// rebased tip must carry exactly as `content`.
fn land<B: TerminalBackend>(
    env: &Env<'_, B>,
    branch: &str,
    worktree: &Path,
    test_command: &str,
    exempt: &[(String, String)],
    out: &mut dyn Output,
) -> Result<Rebased, Stopped> {
    let repo_root = env.repo_root.as_path();
    let target = env.target.as_str();
    let _panic = PanicRestore;
    if let Err(e) =
        git::rebase_worktree_onto_with(&RUNNER, worktree, target, &resolve_checkbox_conflict)
    {
        restore()?;
        return Ok(Rebased::Skipped(format!("rebase failed: {e}")));
    }
    // The worktree's HEAD stands in when the branch tip cannot be read.
    let after = match git::branch_tip(repo_root, branch) {
        Ok(sha) => sha,
        Err(e) => match worktree_head(worktree) {
            Some(sha) => sha,
            None => return Err(fail(e)),
        },
    };
    if let Some(state) = in_flight().as_mut() {
        state.after = Some(after.clone());
    }
    if let Some((path, _)) = exempt.iter().find(|(path, union)| {
        git::file_at_with(&RUNNER, repo_root, &after, path).as_ref() != Some(union)
    }) {
        restore()?;
        return Ok(Rebased::Skipped(format!(
            "rebase failed: {path} does not carry exactly the ticks of both sides"
        )));
    }
    let log = env.repo_root.join(".git-paw").join("tmp");
    let on_spawn = |group: Option<u32>| {
        if let Some(state) = in_flight().as_mut() {
            state.test_group = group;
        }
    };
    if let Err(reason) = run_test_command(
        &RUNNER,
        test_command,
        worktree,
        &log,
        TEST_TIMEOUT,
        &on_spawn,
    ) {
        restore()?;
        return Ok(Rebased::Skipped(reason));
    }
    // Integrate exactly the tested tip, as a fast-forward of the target
    // as it stands now.
    let facts = match observe_integration(repo_root, branch, target, env.strategy) {
        Ok(facts) => facts,
        Err(e) => return Err(fail(e)),
    };
    let plan = decide_integration(&facts, env.strategy);
    let from = match &plan {
        _ if facts.branch_tip != after => {
            restore()?;
            return Ok(Rebased::Skipped(
                "the branch moved during the re-test".to_string(),
            ));
        }
        IntegrationPlan::FastForward { from, to } if *to == after => from.clone(),
        _ => {
            restore()?;
            return Ok(Rebased::Skipped(
                "the target moved during the re-test".to_string(),
            ));
        }
    };
    // Under the lock: an interrupt waits for the fast-forward to finish
    // or fail, and finds nothing to restore once it landed.
    let mut held = in_flight();
    match fast_forward(repo_root, target, &from, &after) {
        Ok(()) => {
            *held = None;
            drop(held);
            out.line(&format!(
                "Fast-forwarded '{target}' to '{branch}' ({}).",
                after.get(..12).unwrap_or(&after)
            ));
            Ok(Rebased::Integrated)
        }
        Err(error) => {
            let restored = held.take().map_or(Ok(()), |state| state.restore());
            drop(held);
            match restored {
                Ok(()) => Err(Stopped {
                    error,
                    partial: None,
                }),
                Err(e) => Err(unrestored(e)),
            }
        }
    }
}

/// Restores the in-flight branch. When that is not safe, the error stops
/// the queue with the branch recorded as skipped and the reason naming the
/// tip to restore.
fn restore() -> Result<(), Stopped> {
    restore_in_flight().map_err(unrestored)
}

/// Restores the in-flight branch after `error`, then stops the queue with
/// it — or with the restore's own failure when the branch stayed rebased.
fn fail(error: PawError) -> Stopped {
    match restore_in_flight() {
        Ok(()) => Stopped {
            error,
            partial: None,
        },
        Err(e) => unrestored(e),
    }
}

fn unrestored(error: PawError) -> Stopped {
    Stopped {
        partial: Some(format!("{UNRESTORED}: {error}")),
        error,
    }
}

/// The commit `worktree`'s `HEAD` points at.
fn worktree_head(worktree: &Path) -> Option<String> {
    let cwd = worktree.to_string_lossy();
    RUNNER
        .run("git", &["-C", &cwd, "rev-parse", "HEAD"])
        .ok()
        .filter(|o| o.success)
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Takes a live agent's surface: idle, claimed, and read with a profile that
/// can tell mid-response at all. `Err` is "agent busy".
fn claim_live<B: TerminalBackend>(
    env: &Env<'_, B>,
    surface: &LiveSurface,
) -> Result<Option<PaneClaim>, ()> {
    if !can_tell_busy(&surface.profile.mid_response_markers) {
        return Err(());
    }
    claim_idle_surface(
        env.backend,
        &env.repo_root,
        &surface.session,
        surface.position,
        &surface.profile,
    )
    .map(Some)
    .map_err(|_| ())
}

/// Whether `profile` can tell a mid-response surface from an idle one at
/// all; one that cannot is never trusted to report idle.
fn can_tell_busy(mid_response_markers: &[String]) -> bool {
    !mid_response_markers.is_empty()
}

/// Runs `command` in `worktree` through `/bin/sh -c`, the way the
/// `[worktree.hooks]` commands run, killing it after `timeout`. Its output
/// goes to a log under `log_dir`. `Err` carries the failure as a skip reason.
pub(super) fn run_test_command(
    runner: &dyn CommandRunner,
    command: &str,
    worktree: &Path,
    log_dir: &Path,
    timeout: Duration,
    on_spawn: &dyn Fn(Option<u32>),
) -> Result<(), String> {
    std::fs::create_dir_all(log_dir)
        .map_err(|e| format!("tests could not run after rebase: {e}"))?;
    let log = log_dir.join(format!("finish-test-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let spec = SpawnSpec {
        program: "/bin/sh".to_string(),
        args: vec!["-c".to_string(), command.to_string()],
        cwd: worktree.to_path_buf(),
        stdin: Vec::new(),
        env: Vec::new(),
        env_remove: Vec::new(),
        new_process_group: true,
        output_log: Some(log.clone()),
        stdout_log: None,
        timeout,
        ..Default::default()
    };
    let mut child = runner
        .spawn(&spec)
        .map_err(|e| format!("tests could not run after rebase: {e}"))?;
    on_spawn(Some(child.id()));
    let state = loop {
        match child.poll() {
            Ok(ChildState::Running) => std::thread::sleep(Duration::from_millis(100)),
            Ok(state) => break state,
            Err(e) => {
                let _ = child.kill_group();
                on_spawn(None);
                return Err(format!("tests could not run after rebase: {e}"));
            }
        }
    };
    on_spawn(None);
    let output = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    let last = output
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(str::trim);
    let why = match state {
        ChildState::Exited(Some(0)) => return Ok(()),
        ChildState::Exited(Some(code)) => format!("exit {code}"),
        ChildState::Exited(None) => "a signal".to_string(),
        ChildState::TimedOut | ChildState::Running => {
            format!("timed out after {}s", timeout.as_secs())
        }
    };
    Err(match last {
        Some(line) => format!("tests failed after rebase ({why}): {line}"),
        None => format!("tests failed after rebase ({why})"),
    })
}

/// A live agent's surface: where it is and how to read it.
pub(super) struct LiveSurface {
    session: crate::domain::SessionName,
    position: usize,
    profile: crate::config::CompiledPromptProfile,
}

/// Whether a branch's agent is live, as far as finish can tell.
pub(super) enum SurfaceState {
    /// No session entry, or its session is not running.
    NotLive,
    /// The agent's surface, found and readable.
    Live(Box<LiveSurface>),
    /// The session runs and records the agent, but its surface could not be
    /// found or read: treated as live and busy, never as idle.
    Unreadable,
}

/// The state of the agent recorded by `entry`.
pub(super) fn surface_state<B: TerminalBackend>(
    env: &Env<'_, B>,
    entry: Option<&crate::session::WorktreeEntry>,
    out: &mut dyn Output,
) -> SurfaceState {
    let (Some(existing), Some(entry)) = (env.existing.as_ref(), entry) else {
        return SurfaceState::NotLive;
    };
    surface_state_of(
        env.backend,
        &existing.session_name,
        &entry.branch,
        entry.worktree_path.as_path(),
        &entry.cli,
        &env.ctx.config_or_default(out).clis,
    )
}

/// The state of the agent on `branch`, started in `worktree` with `cli`, in
/// `session`.
fn surface_state_of<B: TerminalBackend>(
    backend: &B,
    session: &crate::domain::SessionName,
    branch: &str,
    worktree: &Path,
    cli: &str,
    clis: &std::collections::HashMap<String, crate::config::CustomCli>,
) -> SurfaceState {
    match backend.session_alive(session) {
        Ok(false) => return SurfaceState::NotLive,
        Ok(true) => {}
        Err(_) => return SurfaceState::Unreadable,
    }
    let agent_id = crate::domain::BranchName::new(branch).agent_id();
    let roster = [(agent_id.as_str(), worktree)];
    let Ok(surfaces) = backend.list_surfaces(session) else {
        return SurfaceState::Unreadable;
    };
    let Some(position) = surfaces
        .into_iter()
        .find(|s| {
            s.owner
                .as_deref()
                .is_some_and(|owner| crate::surface::resolve_agent(owner, roster).is_some())
        })
        .map(|s| s.position)
    else {
        return SurfaceState::Unreadable;
    };
    match crate::agent_cli::CliProfile::resolve(cli, clis).compiled_prompt_profile() {
        Ok(profile) => SurfaceState::Live(Box::new(LiveSurface {
            session: session.clone(),
            position,
            profile,
        })),
        Err(_) => SurfaceState::Unreadable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_runner::RealCommandRunner;

    fn run(command: &str, timeout: Duration) -> Result<(), String> {
        let dir = tempfile::TempDir::new().unwrap();
        run_test_command(
            &RealCommandRunner,
            command,
            dir.path(),
            &dir.path().join("logs"),
            timeout,
            &|_| {},
        )
    }

    #[test]
    fn a_passing_test_command_is_ok_and_a_failing_one_names_its_last_line() {
        assert_eq!(run("true", Duration::from_secs(30)), Ok(()));
        let err = run("echo one; echo boom >&2; exit 4", Duration::from_secs(30)).unwrap_err();
        assert_eq!(err, "tests failed after rebase (exit 4): boom");
    }

    #[test]
    fn a_hung_test_command_is_killed_at_its_timeout() {
        let err = run("sleep 30", Duration::from_millis(300)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
    }

    #[test]
    fn the_test_command_runs_in_the_worktree() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("marker"), "").unwrap();
        assert_eq!(
            run_test_command(
                &RealCommandRunner,
                "test -f marker",
                dir.path(),
                &dir.path().join("logs"),
                Duration::from_secs(30),
                &|_| {},
            ),
            Ok(())
        );
    }

    fn session() -> crate::domain::SessionName {
        crate::domain::SessionName::from_recorded("paw-q".to_string())
    }

    fn state_of(backend: &crate::terminal::fake::FakeBackend, cli: &str) -> SurfaceState {
        surface_state_of(
            backend,
            &session(),
            "feat/b",
            Path::new("/repo-feat-b"),
            cli,
            &std::collections::HashMap::new(),
        )
    }

    #[test]
    fn a_session_that_is_not_running_has_no_live_agent() {
        let backend = crate::terminal::fake::FakeBackend::new();
        backend.script_session("paw-q", false, crate::terminal::SessionLiveness::Stale);
        assert!(matches!(
            state_of(&backend, "claude"),
            SurfaceState::NotLive
        ));
    }

    #[test]
    fn a_running_session_without_the_agents_surface_is_unreadable_not_idle() {
        let backend = crate::terminal::fake::FakeBackend::new().with_surface(
            "paw-q",
            1,
            Some(Path::new("/elsewhere")),
        );
        backend.script_session("paw-q", true, crate::terminal::SessionLiveness::Alive);
        assert!(matches!(
            state_of(&backend, "claude"),
            SurfaceState::Unreadable
        ));
    }

    #[test]
    fn the_agents_surface_in_a_running_session_is_live() {
        let backend = crate::terminal::fake::FakeBackend::new().with_surface(
            "paw-q",
            2,
            Some(Path::new("/repo-feat-b")),
        );
        backend.script_session("paw-q", true, crate::terminal::SessionLiveness::Alive);
        match state_of(&backend, "claude") {
            SurfaceState::Live(surface) => {
                assert_eq!(surface.position, 2);
                assert!(can_tell_busy(&surface.profile.mid_response_markers));
            }
            _ => panic!("expected a live surface"),
        }
    }

    #[test]
    fn a_profile_without_mid_response_markers_cannot_report_idle() {
        assert!(!can_tell_busy(&[]));
        assert!(can_tell_busy(&["esc to interrupt".to_string()]));
    }
}
