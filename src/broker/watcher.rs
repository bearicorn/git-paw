//! Git-status polling watcher.
//!
//! Each `WatchTarget` spawns one async task that runs `git status --porcelain`
//! in the worktree every [`POLL_INTERVAL`]. When the set of reported paths
//! differs from the previous tick, the watcher publishes `agent.status` with
//! the current paths in `modified_files`.
//!
//! The watcher inherits git's exclusion rules (`.gitignore`, `.git/` internals)
//! instead of maintaining a hand-rolled filter list.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::messages::{BrokerMessage, StatusPayload};
use super::{BrokerState, WatchTarget, delivery};

/// Interval between `git status --porcelain` polls.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Decides whether the watcher should publish `working` for an observed
/// git-status change, given the agent's current broker status, the time since
/// its last `committed` event (if any), and the configured post-commit
/// re-entry TTL (bug 8).
///
/// - When the agent is **not** in the `committed` state, the watcher publishes
///   `working` exactly as in v0.5.0.
/// - When the agent **is** `committed`:
///   - `ttl == 0` suppresses the publish (committed stays terminal — the
///     v0.5.0 opt-out model).
///   - otherwise the publish fires only when the elapsed time since the
///     committed event is within `ttl`; past the window the agent is
///     considered settled and the watcher suppresses the publish.
#[must_use]
pub fn should_republish_working(
    status: &str,
    since_committed: Option<Duration>,
    ttl: Duration,
) -> bool {
    if status != "committed" {
        return true;
    }
    if ttl.is_zero() {
        return false;
    }
    match since_committed {
        Some(elapsed) => elapsed <= ttl,
        None => false,
    }
}

/// Parses `git status --porcelain` output into a sorted, deduplicated list of paths.
///
/// Each porcelain line looks like `XY PATH` or `XY PATH1 -> PATH2` for renames.
/// For renames, both the source and destination paths are reported.
fn parse_porcelain(stdout: &str) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    for line in stdout.lines() {
        if line.len() < 4 {
            continue;
        }
        // Skip the two-character status prefix and the separating space.
        let rest = &line[3..];
        if let Some((from, to)) = rest.split_once(" -> ") {
            paths.push(from.trim().to_string());
            paths.push(to.trim().to_string());
        } else {
            paths.push(rest.trim().to_string());
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

/// A `git` command in `worktree` with optional locks disabled, so a poll never
/// takes the worktree's `index.lock` (plain `git status` may, to refresh the
/// index) and never makes a concurrent rebase, commit or merge fail on it.
fn git_without_locks(worktree: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("git");
    command.arg("--no-optional-locks").current_dir(worktree);
    command
}

/// Entries git keeps in a worktree's gitdir while a rebase, `git am`, merge,
/// cherry-pick or revert is in progress (`sequencer` for a multi-commit
/// cherry-pick or revert).
const HISTORY_OPERATION_MARKERS: [&str; 6] = [
    "rebase-merge",
    "rebase-apply",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "sequencer",
];

/// Whether a rebase, `git am`, merge or cherry-pick is in progress in
/// `worktree`. Its dirty set is then conflict markers and replays, not edits.
/// `false` when the gitdir cannot be resolved.
async fn history_operation_in_progress(worktree: &Path) -> bool {
    let Ok(output) = git_without_locks(worktree)
        .arg("rev-parse")
        .arg("--absolute-git-dir")
        .output()
        .await
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let git_dir = std::path::PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    HISTORY_OPERATION_MARKERS
        .iter()
        .any(|marker| git_dir.join(marker).exists())
}

/// Runs `git status --porcelain` in `worktree` and returns the parsed path list.
///
/// Returns `None` when git is unavailable or the command fails — callers treat
/// that as "no change detected this tick" and retry on the next interval.
async fn run_git_status(worktree: &Path) -> Option<Vec<String>> {
    let output = git_without_locks(worktree)
        .arg("status")
        .arg("--porcelain")
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Some(parse_porcelain(&stdout))
}

/// Reads the worktree's current `HEAD` commit.
///
/// Returns `None` when git is unavailable, the command fails, or the branch
/// has no commit yet — callers treat that as "no observation this tick".
async fn run_git_head(worktree: &Path) -> Option<String> {
    let output = git_without_locks(worktree)
        .arg("rev-parse")
        .arg("HEAD")
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let head = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if head.is_empty() { None } else { Some(head) }
}

/// Whether an observed `HEAD` commit means this agent's branch tip moved.
///
/// The first observation is the baseline — a watcher starting up has not
/// witnessed a commit, it has merely learned where the branch already was —
/// so progress is only a *change* from a previously observed commit.
#[must_use]
pub fn head_moved(previous: Option<&str>, current: &str) -> bool {
    previous.is_some_and(|prev| prev != current)
}

/// Watches a single worktree, publishing `agent.status` when git-status output changes.
///
/// The task runs until the broker's shutdown signal fires. Each iteration waits
/// [`POLL_INTERVAL`] and then checks `git status --porcelain`. If the result
/// differs from the previous tick, it publishes a status message.
pub async fn watch_worktree(
    state: Arc<BrokerState>,
    target: WatchTarget,
    shutdown: tokio::sync::watch::Receiver<bool>,
) {
    // A token no one cancels: the sender is held for the task's life.
    let (_never, cancel) = tokio::sync::watch::channel(false);
    watch_worktree_until(state, target, shutdown, cancel).await;
}

/// Starts the watcher for `target` on the current tokio runtime with its own
/// cancel token, and records the token so `DELETE /watch` can stop exactly
/// this watcher ([`BrokerState::stop_watcher`]).
pub fn spawn_watcher(
    state: &Arc<BrokerState>,
    target: WatchTarget,
    shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let path = target.worktree_path.clone();
    let task = tokio::spawn(watch_worktree_until(
        Arc::clone(state),
        target,
        shutdown,
        cancel_rx,
    ));
    state.record_watcher(path, cancel_tx, task);
}

/// [`watch_worktree`] that also exits when `cancel` flips to `true`.
async fn watch_worktree_until(
    state: Arc<BrokerState>,
    target: WatchTarget,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
    mut cancel: tokio::sync::watch::Receiver<bool>,
) {
    let mut previous: Option<Vec<String>> = None;
    let mut previous_head: Option<String> = None;
    let mut ticker = tokio::time::interval(POLL_INTERVAL);
    // Skip the immediate first tick so we wait one interval before the first poll.
    ticker.tick().await;
    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            changed = cancel.changed() => {
                if changed.is_err() || *cancel.borrow() {
                    break;
                }
            }
        }

        // Branch-tip observation, beside `git status` on the same tick: a
        // moved `HEAD` is wave progress even when nothing else happens
        // (`broker-runtime`'s "A moved branch tip is progress").
        //
        // Taken FIRST, before any of the `git status` early exits. The most
        // likely reason `git status` fails transiently is `index.lock`
        // contention — which is to say, while the agent is committing, which
        // is exactly the tick whose HEAD change matters. A failed
        // `rev-parse` leaves `previous_head` untouched, so it can never
        // manufacture a move.
        if let Some(head) = run_git_head(&target.worktree_path).await {
            if head_moved(previous_head.as_deref(), &head) {
                state.mark_progress();
            }
            previous_head = Some(head);
        }

        let Some(current) = run_git_status(&target.worktree_path).await else {
            // `git status` failed. Distinguish a transient failure (retry next
            // tick) from a vanished worktree: when the worktree no longer
            // exists on disk, deregister it and stop this task. This is the
            // prune path for `git paw remove` — a later re-registration of the
            // same path spawns a fresh watcher.
            if !target.worktree_path.as_path().exists() {
                state.forget_watch_target(&target.worktree_path);
                break;
            }
            continue;
        };

        if previous.as_ref() == Some(&current) {
            continue;
        }

        // Mid-rebase, -merge or -cherry-pick the dirty set is conflict markers
        // and replayed commits, not edits. `previous` is left alone, so the
        // first differing set after the operation publishes as usual.
        if history_operation_in_progress(&target.worktree_path).await {
            continue;
        }

        // Skip the very first baseline when the worktree is clean. We only
        // want to announce the agent once it has actual dirty state; otherwise
        // a quiet worktree would publish an empty status on startup with no
        // useful information.
        if previous.is_none() && current.is_empty() {
            previous = Some(current);
            continue;
        }

        // Bug 8: gate the `working` publish against the post-commit re-entry
        // TTL. Read the agent's status, time-since-committed, and the
        // configured TTL under a short read lock (never held across an await).
        let (status, since_committed, ttl) = {
            let inner = state.read();
            let ttl = inner.republish_working_ttl;
            let rec = inner.agents.get(&target.agent_id);
            let status = rec.map(|r| r.status.clone()).unwrap_or_default();
            let since = rec.and_then(|r| r.last_committed_at).map(|t| t.elapsed());
            (status, since, ttl)
        };
        if !should_republish_working(&status, since_committed, ttl) {
            // Agent is settled at `committed`; absorb the change as the new
            // baseline without re-publishing `working`.
            previous = Some(current);
            continue;
        }

        let msg = BrokerMessage::Status {
            agent_id: target.agent_id.clone(),
            payload: StatusPayload {
                status: "working".to_string(),
                modified_files: current.clone(),
                message: None,
                ..Default::default()
            },
        };
        delivery::publish_message(&state, &msg);
        previous = Some(current);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // === Bug 8: post-commit re-entry decision (should_republish_working) ===

    #[test]
    fn non_committed_status_always_publishes() {
        // Normal operation: a working agent publishes regardless of TTL.
        assert!(should_republish_working(
            "working",
            None,
            Duration::from_secs(45)
        ));
        assert!(should_republish_working("idle", None, Duration::ZERO));
    }

    #[test]
    fn committed_within_ttl_republishes() {
        assert!(should_republish_working(
            "committed",
            Some(Duration::from_secs(10)),
            Duration::from_secs(45)
        ));
    }

    #[test]
    fn committed_past_ttl_does_not_republish() {
        assert!(!should_republish_working(
            "committed",
            Some(Duration::from_secs(290)),
            Duration::from_secs(45)
        ));
    }

    #[test]
    fn committed_with_zero_ttl_does_not_republish() {
        // Opt-out: TTL=0 keeps committed terminal even within "0 seconds".
        assert!(!should_republish_working(
            "committed",
            Some(Duration::from_secs(0)),
            Duration::ZERO
        ));
    }

    #[test]
    fn committed_without_timestamp_does_not_republish() {
        assert!(!should_republish_working(
            "committed",
            None,
            Duration::from_secs(45)
        ));
    }

    #[test]
    fn parse_porcelain_handles_modified_and_untracked() {
        let input = " M src/main.rs\n?? new_file.txt\nM  src/lib.rs\n";
        let parsed = parse_porcelain(input);
        assert_eq!(
            parsed,
            vec![
                "new_file.txt".to_string(),
                "src/lib.rs".to_string(),
                "src/main.rs".to_string(),
            ]
        );
    }

    #[test]
    fn parse_porcelain_handles_renames() {
        let input = "R  old.rs -> new.rs\n";
        let parsed = parse_porcelain(input);
        assert_eq!(parsed, vec!["new.rs".to_string(), "old.rs".to_string()]);
    }

    #[test]
    fn parse_porcelain_empty_is_empty_vec() {
        assert!(parse_porcelain("").is_empty());
    }

    #[test]
    fn parse_porcelain_dedupes() {
        let input = " M a.rs\n M a.rs\n";
        let parsed = parse_porcelain(input);
        assert_eq!(parsed, vec!["a.rs".to_string()]);
    }

    fn init_test_repo(dir: &std::path::Path) {
        use std::process::Command;
        let run = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .expect("git command failed");
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.email", "test@example.com"]);
        run(&["config", "user.name", "test"]);
        run(&["commit", "--allow-empty", "-m", "root", "-q"]);
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn run_git_status_detects_new_file() {
        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());
        std::fs::write(tmp.path().join("hello.txt"), "hi").unwrap();
        let result = run_git_status(tmp.path()).await.unwrap();
        assert!(
            result.iter().any(|p| p == "hello.txt"),
            "expected hello.txt in {result:?}"
        );
    }

    /// Polls `done` until it holds or 20 s pass. The watcher runs git on each
    /// tick, which a busy machine slows down, so a test waits for the outcome
    /// instead of for a fixed number of ticks.
    async fn wait_for(mut done: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !done() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Spec scenario: multiple writes within the TTL republish `working`
    /// exactly once (the 2s poll coalesces a burst into one tick).
    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn watch_worktree_burst_republishes_working_once() {
        use crate::broker::BrokerState;
        use crate::broker::messages::{ArtifactPayload, BrokerMessage};

        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());

        let state = Arc::new(BrokerState::new(None));
        super::delivery::publish_message(
            &state,
            &BrokerMessage::Artifact {
                agent_id: "feat-b".to_string(),
                payload: ArtifactPayload {
                    status: "committed".to_string(),
                    exports: vec![],
                    modified_files: vec![],
                    sha: None,
                },
            },
        );

        let (tx, rx) = tokio::sync::watch::channel(false);
        let target = WatchTarget {
            agent_id: "feat-b".to_string(),
            cli: "claude".to_string(),
            worktree_path: tmp.path().to_path_buf(),
        };
        let handle = tokio::spawn(watch_worktree(Arc::clone(&state), target, rx));

        // Burst: ten files written well within one poll interval.
        tokio::time::sleep(Duration::from_millis(300)).await;
        for i in 0..10 {
            std::fs::write(tmp.path().join(format!("f{i}.rs")), "x").unwrap();
        }

        // Ten writes should cause one republish, not one per file. Wait for
        // the first, then one more poll, so a second one would show up.
        wait_for(|| {
            state
                .read()
                .message_log
                .iter()
                .filter(|(_, _, m)| {
                    matches!(m, BrokerMessage::Status { agent_id, payload }
                            if agent_id == "feat-b" && payload.status == "working")
                })
                .count()
                > 0
        })
        .await;
        tokio::time::sleep(POLL_INTERVAL + Duration::from_millis(800)).await;

        let working_count = {
            let inner = state.read();
            inner
                .message_log
                .iter()
                .filter(|(_, _, m)| {
                    matches!(m, BrokerMessage::Status { agent_id, payload }
                        if agent_id == "feat-b" && payload.status == "working")
                })
                .count()
        };
        assert_eq!(
            working_count, 1,
            "a burst of writes within one poll interval must republish working exactly once"
        );

        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
    }

    // === Branch-tip observation (wave progress) ===

    /// The first `HEAD` the watcher sees is a baseline, not a commit it
    /// witnessed — only a *change* from a previously observed commit is
    /// progress.
    #[test]
    fn the_first_head_observation_is_a_baseline_not_progress() {
        assert!(!head_moved(None, "aaaa111"));
        assert!(!head_moved(Some("aaaa111"), "aaaa111"));
        assert!(head_moved(Some("aaaa111"), "bbbb222"));
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn run_git_head_reads_the_current_commit() {
        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());
        let head = run_git_head(tmp.path()).await.expect("HEAD must resolve");
        assert_eq!(head.len(), 40, "a full object id, got {head:?}");
    }

    /// `broker-runtime` scenario "A moved branch tip is progress": the
    /// watcher observes `HEAD` at commit A, the agent commits, and the next
    /// tick's observation of commit B advances the wave clock — with no
    /// message published at all.
    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn a_moved_branch_tip_advances_the_wave_clock() {
        use crate::broker::BrokerState;
        use std::process::Command;

        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());

        let state = Arc::new(BrokerState::new(None));
        let (tx, rx) = tokio::sync::watch::channel(false);
        let target = WatchTarget {
            agent_id: "feat-tip".to_string(),
            cli: "claude".to_string(),
            worktree_path: tmp.path().to_path_buf(),
        };
        let handle = tokio::spawn(watch_worktree(Arc::clone(&state), target, rx));

        // Let the watcher take its baseline observation of commit A.
        tokio::time::sleep(POLL_INTERVAL + Duration::from_millis(500)).await;
        // Age the wave so a later advance is unmistakable.
        let aged = state.wave_status().last_progress_unix_secs - 100;
        state.set_last_progress_unix_secs(aged);

        // The agent commits: HEAD moves from A to B.
        let run = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(tmp.path())
                .output()
                .expect("git command failed");
        };
        // An EMPTY commit: `git status` is clean before and after, so the
        // watcher publishes no `agent.status` and the only thing that can
        // move the wave clock is the HEAD observation itself. A commit that
        // dirtied the worktree would let a status publish pass this test
        // even if the HEAD check were deleted.
        run(&["commit", "--allow-empty", "-m", "ship it", "-q"]);

        tokio::time::sleep(POLL_INTERVAL + Duration::from_millis(800)).await;

        assert!(
            state.read().message_log.is_empty(),
            "precondition: a clean worktree must publish nothing, so only the \
             HEAD observation can have moved the wave clock"
        );
        assert!(
            state.wave_status().last_progress_unix_secs > aged,
            "observing a moved HEAD must advance last_progress_unix_secs"
        );

        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn run_git_status_respects_gitignore() {
        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());
        std::fs::write(tmp.path().join(".gitignore"), "target/\n").unwrap();
        std::fs::create_dir(tmp.path().join("target")).unwrap();
        std::fs::write(tmp.path().join("target").join("build.o"), "x").unwrap();
        let result = run_git_status(tmp.path()).await.unwrap();
        assert!(
            !result.iter().any(|p| p.starts_with("target/")),
            "target/ should be filtered by gitignore, got {result:?}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn watch_worktree_publishes_on_change() {
        use crate::broker::BrokerState;
        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());

        let state = Arc::new(BrokerState::new(None));
        let (tx, rx) = tokio::sync::watch::channel(false);
        let target = WatchTarget {
            agent_id: "feat-x".to_string(),
            cli: "claude".to_string(),
            worktree_path: tmp.path().to_path_buf(),
        };
        let state_clone = Arc::clone(&state);
        let handle = tokio::spawn(watch_worktree(state_clone, target, rx));

        // Give the first tick a chance, then create a file.
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::write(tmp.path().join("change.txt"), "hello").unwrap();

        // Wait long enough for at least two poll intervals.
        wait_for(|| {
            state
                .read()
                .agents
                .get("feat-x")
                .is_some_and(|r| r.last_message.is_some())
        })
        .await;

        let msg = {
            let inner = state.read();
            let record = inner
                .agents
                .get("feat-x")
                .expect("watcher should register the agent");
            record
                .last_message
                .clone()
                .expect("watcher should publish a message")
        };
        match msg {
            BrokerMessage::Status { agent_id, payload } => {
                assert_eq!(agent_id, "feat-x");
                assert!(payload.modified_files.iter().any(|p| p == "change.txt"));
            }
            other => panic!("expected Status message, got {other:?}"),
        }

        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
    }

    /// Spec scenario (task 5.5): an agent commits, the broker records
    /// `committed`, then the agent keeps editing — the watcher re-publishes
    /// `working`, so the record transitions `committed` -> `working`.
    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn watch_worktree_reenters_working_after_commit() {
        use crate::broker::BrokerState;
        use crate::broker::messages::{ArtifactPayload, BrokerMessage};

        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());

        let state = Arc::new(BrokerState::new(None));
        // Record a committed artifact so the agent is in the committed state
        // with a fresh last_committed_at (default TTL is 60s).
        super::delivery::publish_message(
            &state,
            &BrokerMessage::Artifact {
                agent_id: "feat-x".to_string(),
                payload: ArtifactPayload {
                    status: "committed".to_string(),
                    exports: vec![],
                    modified_files: vec![],
                    sha: None,
                },
            },
        );
        assert_eq!(state.read().agents["feat-x"].status, "committed");

        let (tx, rx) = tokio::sync::watch::channel(false);
        let target = WatchTarget {
            agent_id: "feat-x".to_string(),
            cli: "claude".to_string(),
            worktree_path: tmp.path().to_path_buf(),
        };
        let handle = tokio::spawn(watch_worktree(Arc::clone(&state), target, rx));

        // Agent keeps editing after the commit.
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::write(tmp.path().join("more_work.rs"), "fn extra() {}").unwrap();

        wait_for(|| state.read().agents["feat-x"].status == "working").await;

        assert_eq!(
            state.read().agents["feat-x"].status,
            "working",
            "watcher must re-enter working after a post-commit edit within TTL"
        );

        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
    }

    /// With TTL=0 the post-commit edit must NOT re-publish `working` — the
    /// dashboard keeps showing `committed` (v0.5.0 opt-out).
    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn watch_worktree_does_not_reenter_when_ttl_zero() {
        use crate::broker::BrokerState;
        use crate::broker::messages::{ArtifactPayload, BrokerMessage};

        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());

        let state = Arc::new(BrokerState::new(None));
        state.set_republish_working_ttl(Duration::ZERO);
        super::delivery::publish_message(
            &state,
            &BrokerMessage::Artifact {
                agent_id: "feat-z".to_string(),
                payload: ArtifactPayload {
                    status: "committed".to_string(),
                    exports: vec![],
                    modified_files: vec![],
                    sha: None,
                },
            },
        );

        let (tx, rx) = tokio::sync::watch::channel(false);
        let target = WatchTarget {
            agent_id: "feat-z".to_string(),
            cli: "claude".to_string(),
            worktree_path: tmp.path().to_path_buf(),
        };
        let handle = tokio::spawn(watch_worktree(Arc::clone(&state), target, rx));

        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::write(tmp.path().join("more_work.rs"), "fn extra() {}").unwrap();
        tokio::time::sleep(POLL_INTERVAL + Duration::from_millis(800)).await;

        assert_eq!(
            state.read().agents["feat-z"].status,
            "committed",
            "with TTL=0 the watcher must not re-enter working after commit"
        );

        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
    }

    /// Spec scenario (task 3.2): when a watched worktree disappears (the
    /// `git paw remove` prune path), the watcher deregisters it from the live
    /// target set and exits, so a later re-add of the same path spawns a fresh
    /// watcher.
    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn watch_worktree_prunes_vanished_worktree() {
        use crate::broker::BrokerState;
        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());
        let path = tmp.path().to_path_buf();

        let state = Arc::new(BrokerState::new(None));
        let target = WatchTarget {
            agent_id: "feat-gone".to_string(),
            cli: "claude".to_string(),
            worktree_path: path.clone(),
        };
        assert!(state.register_watch_target(&target));

        let (tx, rx) = tokio::sync::watch::channel(false);
        let handle = tokio::spawn(watch_worktree(Arc::clone(&state), target, rx));

        // Let the watcher settle on a baseline, then delete the worktree.
        tokio::time::sleep(Duration::from_millis(300)).await;
        tmp.close().unwrap();

        // Within a couple poll intervals the watcher detects the vanished
        // worktree, prunes it, and exits.
        let joined = tokio::time::timeout(POLL_INTERVAL * 2 + Duration::from_secs(1), handle).await;
        assert!(
            joined.is_ok(),
            "watcher task must exit after its worktree disappears"
        );
        assert!(
            !state.read().watched_paths.contains_key(&path),
            "the vanished worktree must be pruned from the live target set"
        );

        let _ = tx.send(true);
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn watch_worktree_does_not_publish_when_unchanged() {
        use crate::broker::BrokerState;
        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());

        let state = Arc::new(BrokerState::new(None));
        let (tx, rx) = tokio::sync::watch::channel(false);
        let target = WatchTarget {
            agent_id: "feat-y".to_string(),
            cli: "claude".to_string(),
            worktree_path: tmp.path().to_path_buf(),
        };
        let state_clone = Arc::clone(&state);
        let handle = tokio::spawn(watch_worktree(state_clone, target, rx));

        // Let several ticks elapse with no changes.
        tokio::time::sleep(POLL_INTERVAL * 2 + Duration::from_millis(200)).await;

        let has_entry = {
            let inner = state.read();
            inner.agents.contains_key("feat-y")
        };
        assert!(
            !has_entry,
            "no publish expected when git status is unchanged"
        );

        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
    }

    // === commit-event-truth: lock-free polling, silence mid-operation ===

    fn git_ok(dir: &std::path::Path, args: &[&str]) -> bool {
        std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_EDITOR", "true")
            .output()
            .expect("git command failed")
            .status
            .success()
    }

    fn commit_file(dir: &std::path::Path, name: &str, body: &str) {
        std::fs::write(dir.join(name), body).unwrap();
        assert!(git_ok(dir, &["add", name]));
        assert!(git_ok(dir, &["commit", "-q", "-m", name]));
    }

    fn statuses_for(state: &crate::broker::BrokerState, agent: &str) -> Vec<Vec<String>> {
        state
            .read()
            .message_log
            .iter()
            .filter_map(|(_, _, m)| match m {
                BrokerMessage::Status { agent_id, payload } if agent_id == agent => {
                    Some(payload.modified_files.clone())
                }
                _ => None,
            })
            .collect()
    }

    /// Spec scenario "Polling leaves the index untouched".
    #[tokio::test(flavor = "current_thread")]
    #[serial_test::serial]
    async fn polling_leaves_a_stale_index_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        init_test_repo(tmp.path());
        commit_file(tmp.path(), "tracked.txt", "same");
        let index = tmp.path().join(".git").join("index");
        let before = std::fs::metadata(&index).unwrap().modified().unwrap();
        // Rewriting identical content after a second leaves the index's stat
        // data stale: a plain `git status` would refresh and rewrite it.
        std::thread::sleep(Duration::from_millis(1100));
        std::fs::write(tmp.path().join("tracked.txt"), "same").unwrap();

        let files = run_git_status(tmp.path()).await.unwrap();
        assert!(files.is_empty(), "{files:?}");
        let after = std::fs::metadata(&index).unwrap().modified().unwrap();
        assert_eq!(before, after, "a watcher poll must not rewrite the index");
    }

    /// Spec scenario "A long rebase is not stopped by the watcher".
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial_test::serial]
    async fn a_30_commit_rebase_succeeds_under_polling() {
        use crate::broker::BrokerState;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        init_test_repo(&dir);
        assert!(git_ok(&dir, &["checkout", "-q", "-b", "feat"]));
        for i in 0..30 {
            commit_file(&dir, &format!("f{i}.txt"), "x");
        }
        assert!(git_ok(&dir, &["checkout", "-q", "main"]));
        commit_file(&dir, "base.txt", "b");
        assert!(git_ok(&dir, &["checkout", "-q", "feat"]));

        let state = Arc::new(BrokerState::new(None));
        let (tx, rx) = tokio::sync::watch::channel(false);
        let target = WatchTarget {
            agent_id: "feat-rb".to_string(),
            cli: "claude".to_string(),
            worktree_path: dir.clone(),
        };
        let handle = tokio::spawn(watch_worktree(Arc::clone(&state), target, rx));
        tokio::time::sleep(POLL_INTERVAL).await;

        let rebase_dir = dir.clone();
        let ok =
            tokio::task::spawn_blocking(move || git_ok(&rebase_dir, &["rebase", "-q", "main"]))
                .await
                .unwrap();
        assert!(ok, "a rebase must not fail on the watcher's index lock");

        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
    }

    /// Spec scenarios "Conflict markers during a rebase are not published"
    /// and "Publishing resumes after the operation".
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[serial_test::serial]
    async fn a_stopped_rebase_publishes_nothing_until_it_ends() {
        use crate::broker::BrokerState;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        init_test_repo(&dir);
        commit_file(&dir, "a.rs", "base");
        assert!(git_ok(&dir, &["checkout", "-q", "-b", "feat"]));
        commit_file(&dir, "a.rs", "feat side");
        assert!(git_ok(&dir, &["checkout", "-q", "main"]));
        commit_file(&dir, "a.rs", "main side");
        assert!(git_ok(&dir, &["checkout", "-q", "feat"]));
        assert!(
            !git_ok(&dir, &["rebase", "-q", "main"]),
            "precondition: the rebase stops on a conflict"
        );

        let state = Arc::new(BrokerState::new(None));
        let (tx, rx) = tokio::sync::watch::channel(false);
        let target = WatchTarget {
            agent_id: "feat-stop".to_string(),
            cli: "claude".to_string(),
            worktree_path: dir.clone(),
        };
        let handle = tokio::spawn(watch_worktree(Arc::clone(&state), target, rx));
        tokio::time::sleep(POLL_INTERVAL * 2 + Duration::from_millis(500)).await;
        assert!(
            statuses_for(&state, "feat-stop").is_empty(),
            "no status while the rebase is in progress"
        );

        assert!(git_ok(&dir, &["rebase", "--abort"]));
        std::fs::write(dir.join("b.rs"), "new").unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while statuses_for(&state, "feat-stop").is_empty() && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let published = statuses_for(&state, "feat-stop");
        assert!(
            published
                .iter()
                .any(|files| files.contains(&"b.rs".to_string())),
            "{published:?}"
        );
        assert!(
            !published
                .iter()
                .any(|files| files.contains(&"a.rs".to_string())),
            "{published:?}"
        );

        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), handle).await;
    }
}
