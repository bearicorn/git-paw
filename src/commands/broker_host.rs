//! `git paw __broker` — the broker host.
//!
//! Hosts the session's broker in its own process, in a detached service
//! surface of the session (on tmux, a window named `broker`), so the broker
//! outlives — and is independent of — any view of it. It builds the broker
//! state (per-session log, verify-on-commit nudge, seeded orchestrator CLI,
//! role-gating context, learnings aggregator), starts the HTTP server with the
//! repository-identity probe, watchers and the conflict detector, and blocks
//! until shutdown. It renders nothing, needs no `$TMUX`, and sends no
//! keystrokes to any surface.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::broker;
use crate::config::{self, SupervisorConfig};
use crate::domain::SessionName;
use crate::error::PawError;
use crate::git;
use crate::session::store::SessionStore;
use crate::session::{self, Session};

/// How long one wait for a terminal hang-up lasts before the shutdown and
/// orphan checks run again.
const LIFECYCLE_TICK: Duration = Duration::from_millis(500);

/// Builds the broker host's learnings aggregator, seeded from the saved
/// session when there is one.
///
/// `session` is the receipt the host found under its session name. When it
/// is present, [`broker::learnings::LearningsAggregator::seed_from_session`]
/// registers every agent AND records the spec each was launched from —
/// seeding the roster alone leaves the agent → spec mapping empty, which
/// reports every forward conflict cross-spec even between two agents launched
/// from the same spec. On a fresh launch there is no receipt yet: the agents
/// and their spec ids arrive through `POST /watch` instead.
pub(crate) fn build_learnings_aggregator(
    learnings_path: PathBuf,
    supervisor: &SupervisorConfig,
    session: Option<&Session>,
    broker_enabled: bool,
) -> broker::learnings::LearningsAggregator {
    let mut aggregator = broker::learnings::LearningsAggregator::new(learnings_path);
    aggregator.set_broker_publish(
        supervisor
            .learnings_config
            .broker_publish
            .resolve(broker_enabled),
    );
    if let Some(session) = session {
        aggregator.seed_from_session(session);
    }
    aggregator
}

/// The saved session named `session_name`, when it exists AND belongs to
/// `repo_root`.
///
/// Session names are unique only among live terminal sessions, so a stopped
/// receipt of another repository with the same basename can carry this name;
/// seeding from it would bind that repository's port and watch its worktrees.
fn saved_session_for(
    session_name: &SessionName,
    repo_root: &Path,
    dir: &Path,
) -> Result<Option<Session>, PawError> {
    Ok(session::load_session_from(session_name, dir)?
        .filter(|sess| session::session_belongs_to_repo(sess, repo_root)))
}

/// The authority credential the host enforces, resolved in order: the
/// launcher's one-shot hand-off file (consumed), the saved session's
/// `broker_authority`, or — only for a saved session that predates the
/// credential — a freshly minted one, persisted into that session before the
/// host serves. `None` (no hand-off, no saved session) fails closed.
fn resolve_authority(
    session_name: &SessionName,
    saved: Option<&mut Session>,
    dir: &Path,
) -> Result<Option<String>, PawError> {
    if let Some(handed) = session::take_authority_handoff_in(session_name, dir)? {
        return Ok(Some(handed));
    }
    let Some(saved) = saved else {
        return Ok(None);
    };
    // An empty value (a hand-edited or truncated receipt) is no credential.
    if saved.broker_authority.as_deref().is_none_or(str::is_empty) {
        // Two hosts revived together for the same older session would each
        // mint, and the one that binds the port could enforce a value the
        // receipt no longer holds. Back-fill under the session lock, re-reading
        // the receipt there and adopting what another host already saved.
        let credential = SessionStore::in_dir(dir).update(session_name, |s| {
            if let Some(existing) = s.broker_authority.clone().filter(|c| !c.is_empty()) {
                return Ok(existing);
            }
            let minted = session::mint_authority()?;
            s.broker_authority = Some(minted.clone());
            Ok(minted)
        })?;
        saved.broker_authority = Some(credential);
    }
    Ok(saved.broker_authority.clone())
}

/// The event record path resolver the host gives its broker: the record's
/// `events.jsonl` of the session saved as `session_name`, once that session
/// is saved. `None` — no event record — when `[logging]` is disabled.
fn event_record_resolver(
    logging: Option<&config::LoggingConfig>,
    session_name: &SessionName,
    repo_root: &Path,
    dir: &Path,
) -> Option<impl Fn() -> Option<PathBuf> + Send + Sync + 'static> {
    let logging = logging.filter(|l| l.enabled)?.clone();
    let (session_name, repo_root, dir) = (
        session_name.clone(),
        repo_root.to_path_buf(),
        dir.to_path_buf(),
    );
    Some(move || {
        let saved = saved_session_for(&session_name, &repo_root, &dir).ok()??;
        crate::logging::SessionRecord::for_session(Some(&logging), &saved)
            .map(|record| record.events_path())
    })
}

/// The watch targets of a saved session: one per worktree entry.
fn watch_targets_of(session: Option<&Session>) -> Vec<broker::WatchTarget> {
    session
        .map(|sess| {
            sess.worktrees
                .iter()
                .map(|wt| broker::WatchTarget {
                    agent_id: crate::domain::BranchName::new(&wt.branch)
                        .agent_id()
                        .into_string(),
                    cli: wt.cli.clone(),
                    worktree_path: wt.worktree_path.as_path().to_path_buf(),
                    ..Default::default()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Runs the broker host for session `session_name`, logging to `log_path`.
///
/// The launcher hands over the session name and log path because on a fresh
/// launch the session receipt is saved only after the surfaces exist. A
/// saved session with that name, when one exists (recovery, restart from
/// pause), seeds the watch targets and the agent → spec mapping.
///
/// # Errors
/// Returns an error when the repository or config cannot be read, or when the
/// broker cannot bind or probe its port — the host exits non-zero then
/// instead of retrying.
#[allow(clippy::too_many_lines)]
pub fn cmd_broker_host(
    session_name: &SessionName,
    log_path: &Path,
    port: Option<u16>,
) -> Result<(), PawError> {
    let cwd = std::env::current_dir()
        .map_err(|e| PawError::SessionError(format!("cannot read current directory: {e}")))?;
    let repo_root = git::validate_repo(&cwd)?;
    // A config that will not parse must not take the broker down with it: a
    // resume of a session whose config broke since launch still needs its
    // broker, and the saved session supplies the address. Defaults stand in,
    // as they do for the rest of a resume.
    // The host is a background process: the command that launched it showed
    // the config's warnings already.
    let config = config::load_config(&repo_root, None).map_or_else(
        |e| {
            eprintln!("git-paw broker: could not load config ({e}); continuing with defaults");
            config::PawConfig::default()
        },
        config::Loaded::discard_warnings,
    );

    // The conflict detector subsystem runs only when supervisor mode is
    // enabled — its outputs flow through the supervisor inbox and are tagged
    // for the supervisor agent's attention.
    let conflict_cfg = config.coordination_when_coordinated().map(|s| s.conflict);

    // Learnings flush cadence (seconds), passed to start_broker_with so the
    // flush thread spawns with the user-configured cadence.
    let learnings_interval_seconds = config
        .supervisor
        .as_ref()
        .map_or(60, |s| s.learnings_config.flush_interval_seconds);

    // Per-commit verification nudge (default on; opt out with
    // `[supervisor] verify_on_commit_nudge = false`).
    let verify_on_commit_nudge = config
        .supervisor
        .as_ref()
        .is_none_or(SupervisorConfig::verify_on_commit_nudge_enabled);

    // Resolve the supervisor's CLI the same way the launcher did
    // (`[supervisor].cli` > `default_cli`) and seed it authoritatively: the
    // supervisor is not a filesystem watch target, so this is the only
    // deterministic source for its roster CLI column (W15-15).
    let supervisor_cli = config
        .supervisor
        .as_ref()
        .and_then(|s| s.cli.clone())
        .or_else(|| config.default_cli.clone())
        .unwrap_or_default();

    // A saved receipt under this name exists on recovery and restart from
    // pause; a fresh launch saves its receipt only after the surfaces exist,
    // and registers its agents through `POST /watch` instead.
    let sessions_dir = session::sessions_dir()?;
    let mut saved_session = saved_session_for(session_name, &repo_root, &sessions_dir)?;
    // Resolved before the broker serves, so a back-filled credential is
    // already in the receipt when the first request can arrive.
    let authority = resolve_authority(session_name, saved_session.as_mut(), &sessions_dir)?;
    let watch_targets = watch_targets_of(saved_session.as_ref());

    // A saved session's broker address wins over the current config: its
    // agents were handed that URL, which can differ from the config when
    // `[broker] port` changed since the session was saved.
    let mut broker_config = config.broker.clone();
    if let Some(port) = port {
        broker_config.port = Some(port);
    }
    if let Some(sess) = saved_session.as_ref()
        && let (Some(port), Some(bind)) = (sess.broker_port, sess.broker_bind.as_ref())
    {
        broker_config.enabled = true;
        broker_config.port = Some(port);
        broker_config.bind.clone_from(bind);
    }

    let mut broker_state = broker::BrokerState::new(Some(log_path.to_path_buf()))
        .with_repo_root(&repo_root)
        .with_verify_on_commit_nudge(verify_on_commit_nudge)
        .with_seeded_cli(crate::surface::ROOT_AGENT_ID, &supervisor_cli)
        .with_authority(authority);
    if let Some(resolve) = event_record_resolver(
        config.logging.as_ref(),
        session_name,
        &repo_root,
        &sessions_dir,
    ) {
        broker_state = broker_state.with_event_record(resolve);
    }

    // The opsx role-gating context, scoped to the OpenSpec engine. The roster
    // maps each known coding worktree plus the supervisor's repo root; an
    // agent registered later through `/watch` is unmatched, which the guard
    // treats exactly as a matched coding worktree.
    {
        let engine_is_openspec = crate::specs::opsx_role_gating_applies(&config);
        let mut roster: Vec<(String, PathBuf)> = watch_targets
            .iter()
            .map(|t| (t.agent_id.clone(), t.worktree_path.clone()))
            .collect();
        roster.push((crate::opsx::ROOT_AGENT_ID.to_string(), repo_root.clone()));
        broker_state = broker_state.with_role_gating(crate::opsx::RoleGatingContext {
            mode: config.role_gating_mode(),
            engine_is_openspec,
            roster,
            ..Default::default()
        });
    }

    // The learnings aggregator, when supervisor mode + learnings are both
    // enabled.
    if let Some(sup) = config
        .coordination_when_coordinated()
        .filter(|s| s.learnings)
    {
        let aggregator = build_learnings_aggregator(
            repo_root.join(".git-paw").join("session-learnings.md"),
            &sup,
            saved_session.as_ref(),
            broker_config.enabled,
        );
        broker_state.attach_learnings(Arc::new(std::sync::Mutex::new(aggregator)));
    }

    // Ignore SIGINT before anything else: an accidental Ctrl+C in the
    // service surface must not take the broker down.
    ignore_sigint();

    // A bind/probe failure is terminal: emit a diagnostic and exit non-zero
    // rather than retry. The launcher's bounded `/status` wait reports it.
    let handle = match broker::start_broker_with(
        &broker_config,
        broker_state,
        watch_targets,
        conflict_cfg,
        learnings_interval_seconds,
    ) {
        Ok(handle) => handle,
        Err(err) => {
            eprintln!(
                "git-paw broker: failed to start on port {} ({err}); exiting",
                broker_config.url_port()
            );
            return Err(err.into());
        }
    };
    // A broker for this repository already serving the port belongs to
    // another process: idling beside it would leave the launcher talking to a
    // broker this host can neither flush nor stop. Exit instead.
    if handle.is_reattached() {
        eprintln!(
            "git-paw broker: a broker for this repository already serves port {}; exiting",
            broker_config.url_port()
        );
        return Err(PawError::SessionError(format!(
            "a broker for this repository already serves port {}",
            broker_config.url_port()
        )));
    }
    eprintln!(
        "git-paw broker for session '{session_name}' serving {} (log: {})",
        handle.url,
        log_path.display()
    );

    // Set up a flag that SIGHUP sets to signal the host to exit gracefully.
    // tmux sends SIGHUP to a window's process when it kills the window or the
    // session. Without this, the process would be terminated before
    // BrokerHandle::drop runs, losing the final log flush.
    let shutdown = Arc::new(AtomicBool::new(false));

    #[cfg(unix)]
    {
        use std::sync::atomic::AtomicPtr;

        static SHUTDOWN_PTR: AtomicPtr<std::sync::atomic::AtomicBool> =
            AtomicPtr::new(std::ptr::null_mut());

        const SIGHUP: std::ffi::c_int = 1;

        unsafe extern "C" {
            fn signal(signum: std::ffi::c_int, handler: extern "C" fn(std::ffi::c_int)) -> usize;
        }

        extern "C" fn sighup_handler(_: std::ffi::c_int) {
            let ptr = SHUTDOWN_PTR.load(std::sync::atomic::Ordering::Acquire);
            if !ptr.is_null() {
                unsafe {
                    (*ptr).store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }

        // Store the flag pointer so the signal handler can access it.
        SHUTDOWN_PTR.store(
            std::sync::Arc::as_ptr(&shutdown).cast_mut(),
            std::sync::atomic::Ordering::Release,
        );

        // SAFETY: sighup_handler only sets an AtomicBool, which is
        // async-signal-safe. The pointer is valid for the process lifetime.
        unsafe {
            signal(SIGHUP, sighup_handler);
        }
    }

    spawn_pane_sampler(
        Arc::clone(&handle.state),
        session_name.clone(),
        config.clis.clone(),
        Arc::clone(&shutdown),
    );

    // Block until shutdown: SIGHUP, reparented to init, or a controlling
    // terminal it was given hanging up. Each wait is bounded, so every
    // condition is re-checked at least once per tick.
    while !(shutdown.load(Ordering::Relaxed) || crate::dashboard::orphaned()) {
        if crate::dashboard::terminal_hung_up(LIFECYCLE_TICK) {
            break;
        }
    }

    // Dropping the handle runs the final broker-log flush and the learnings
    // shutdown flush.
    drop(handle);
    Ok(())
}

/// How often the host samples each agent's pane for activity.
const PANE_SAMPLE_INTERVAL: Duration = Duration::from_secs(30);

/// Tells a busy agent from a dead one by sampling its pane.
///
/// A pane counts as **active** when its screen shows the CLI mid-response
/// (the prompt profile's `mid_response_markers`, the check `__send` makes)
/// and differs from the previous sample's. A hung stream keeps its
/// mid-response footer but stops changing, so it is never active.
#[derive(Debug, Default)]
struct PaneActivitySampler {
    /// Hash of each agent's previous capture.
    last_capture: std::collections::HashMap<String, u64>,
}

/// An agent to sample: its id, the worktree that owns its pane, and the
/// prompt profile of the CLI running there.
struct SampleTarget {
    agent_id: String,
    worktree: PathBuf,
    profile: config::CompiledPromptProfile,
}

impl PaneActivitySampler {
    /// Captures each target's pane once and returns the agents that are
    /// active, in target order. An agent without a live pane is not active
    /// and forgets its previous capture.
    fn sample<B: crate::terminal::TerminalBackend>(
        &mut self,
        backend: &B,
        session: &SessionName,
        targets: &[SampleTarget],
    ) -> Vec<String> {
        use std::hash::{Hash, Hasher};
        let surfaces = backend.list_surfaces(session).unwrap_or_default();
        let mut active = Vec::new();
        for target in targets {
            let roster = [(target.agent_id.as_str(), target.worktree.as_path())];
            let capture = surfaces
                .iter()
                .find(|s| {
                    s.owner
                        .as_deref()
                        .is_some_and(|owner| crate::surface::resolve_agent(owner, roster).is_some())
                })
                .and_then(|s| backend.capture_tail(&s.id));
            let Some(capture) = capture else {
                self.last_capture.remove(&target.agent_id);
                continue;
            };
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            screen_content(&capture, &target.profile).hash(&mut hasher);
            let hash = hasher.finish();
            let changed = self
                .last_capture
                .insert(target.agent_id.clone(), hash)
                .is_some_and(|previous| previous != hash);
            if changed && crate::supervisor::drive::pane_is_mid_response(&capture, &target.profile)
            {
                active.push(target.agent_id.clone());
            }
        }
        active
    }
}

/// The part of a captured screen that changes only when the agent does
/// something: lines carrying a mid-response marker are dropped, and in the
/// rest every number — with a unit glued to it, as in `4s`, `1m` or `12k` —
/// and every non-ASCII character is removed and whitespace runs collapse.
///
/// A CLI's working line ticks by itself — a spinner glyph and an elapsed
/// timer (`✽ Stewing… (6s · ↓ 321 tokens)`) keep changing while the stream
/// behind them is hung — so hashing the raw capture would read a hung pane
/// as busy forever.
fn screen_content(capture: &str, profile: &config::CompiledPromptProfile) -> String {
    let mut out = String::with_capacity(capture.len());
    for line in capture.lines() {
        let lowered = line.to_ascii_lowercase();
        if profile
            .mid_response_markers
            .iter()
            .any(|marker| lowered.contains(marker.as_str()))
        {
            continue;
        }
        let mut after_number = false;
        let mut words = String::with_capacity(line.len());
        for c in line.chars() {
            if c.is_ascii_digit() || (after_number && c.is_ascii_alphabetic()) {
                after_number = true;
                continue;
            }
            after_number = false;
            if c.is_ascii() {
                words.push(c);
            }
        }
        out.push_str(&words.split_whitespace().collect::<Vec<_>>().join(" "));
        out.push('\n');
    }
    out
}

/// The broker's registered agents as sample targets: each watched worktree,
/// with the prompt profile of its agent's CLI. A profile that does not
/// compile leaves its agent unsampled.
fn sample_targets(
    state: &broker::BrokerState,
    clis: &std::collections::HashMap<String, config::CustomCli>,
) -> Vec<SampleTarget> {
    let inner = state.read();
    let mut targets: Vec<SampleTarget> = inner
        .watched_paths
        .iter()
        .filter_map(|(worktree, agent_id)| {
            let cli = inner.agent_clis.get(agent_id).map_or("", String::as_str);
            let profile = crate::agent_cli::CliProfile::resolve(cli, clis)
                .compiled_prompt_profile()
                .ok()?;
            Some(SampleTarget {
                agent_id: agent_id.clone(),
                worktree: worktree.clone(),
                profile,
            })
        })
        .collect();
    targets.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
    targets
}

/// Samples every registered agent's pane each [`PANE_SAMPLE_INTERVAL`] on
/// its own thread — the backend call blocks, so it stays off the broker's
/// async workers — and records the result on the wave status. Stops once
/// `shutdown` is set.
fn spawn_pane_sampler(
    state: Arc<broker::BrokerState>,
    session: SessionName,
    clis: std::collections::HashMap<String, config::CustomCli>,
    shutdown: Arc<AtomicBool>,
) {
    let spawned = std::thread::Builder::new()
        .name("pane-sampler".to_string())
        .spawn(move || {
            let backend = crate::terminal::tmux::TmuxBackend::new();
            let mut sampler = PaneActivitySampler::default();
            loop {
                let targets = sample_targets(&state, &clis);
                let active = sampler.sample(&backend, &session, &targets);
                state.record_pane_activity(active, now_unix_secs());
                let mut waited = Duration::ZERO;
                while waited < PANE_SAMPLE_INTERVAL {
                    if shutdown.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(LIFECYCLE_TICK);
                    waited += LIFECYCLE_TICK;
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("git-paw broker: pane sampling disabled ({e})");
    }
}

/// Wall-clock seconds since the Unix epoch.
fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Makes `SIGINT` harmless to this process: it is caught by a handler that
/// does nothing, so it neither terminates the host nor triggers shutdown.
#[cfg(unix)]
fn ignore_sigint() {
    const SIGINT: std::ffi::c_int = 2;
    unsafe extern "C" {
        fn signal(signum: std::ffi::c_int, handler: extern "C" fn(std::ffi::c_int)) -> usize;
    }
    extern "C" fn sigint_handler(_: std::ffi::c_int) {}
    // SAFETY: the handler does nothing at all, which is async-signal-safe.
    unsafe {
        signal(SIGINT, sigint_handler);
    }
}

/// Non-unix stub: there is no `SIGINT` disposition to set.
#[cfg(not(unix))]
fn ignore_sigint() {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{SessionStatus, WorktreeEntry};
    use std::time::UNIX_EPOCH;
    use tempfile::TempDir;

    /// A session receipt whose worktree entries carry the given
    /// `(branch, spec_id)` pairs — the shape a spec-driven launch saves.
    fn receipt_with(entries: &[(&str, Option<&str>)]) -> Session {
        Session {
            session_name: crate::domain::SessionName::from_recorded("paw-repo".to_string()),
            repo_path: PathBuf::from("/repo"),
            project_name: "repo".to_string(),
            created_at: UNIX_EPOCH,
            status: SessionStatus::Active,
            worktrees: entries
                .iter()
                .map(|(branch, spec_id)| WorktreeEntry {
                    branch: (*branch).to_string(),
                    worktree_path: crate::domain::WorktreePath::new(PathBuf::from(format!(
                        "/repo/wt/{branch}"
                    ))),
                    cli: "claude".to_string(),
                    profile: None,
                    branch_created: false,
                    base_branch: None,
                    pending_boot_prompt: None,
                    pending_entry_point: None,
                    runtime_slot: None,
                    cli_session_id: None,
                    conversation_started: None,
                    spec_id: spec_id.map(str::to_string),
                    ..crate::session::test_support::worktree_entry()
                })
                .collect(),
            broker_port: None,
            broker_bind: None,
            broker_log_path: None,
            mode: crate::session::SessionMode::Bare,
            dashboard_pane: None,
            layout: None,
            broker_authority: None,
            grid: None,
            orchestrator_invocations: Vec::new(),
            ..crate::session::test_support::session()
        }
    }

    /// A `[conflict-detector]`-tagged forward-conflict feedback message
    /// naming `from` and `other`, as the detector emits it.
    fn forward_conflict(from: &str, other: &str) -> broker::messages::BrokerMessage {
        broker::messages::BrokerMessage::Feedback {
            agent_id: from.to_string(),
            payload: broker::messages::FeedbackPayload {
                from: "conflict-detector".to_string(),
                errors: vec![format!(
                    "[conflict-detector] forward conflict with {other} on src/main.rs"
                )],
            },
        }
    }

    /// `supervisor-learnings`' "The spec mapping is seeded from the persisted
    /// session": the host's aggregator, built for a saved receipt, SHALL know
    /// the agent → spec mapping with no further call.
    ///
    /// This asserts the *wiring*, not the helper. `seed_from_session` has its
    /// own unit tests, but those would stay green if the host never called it.
    #[test]
    fn dashboard_aggregator_is_seeded_from_the_session_receipt() {
        let tmp = TempDir::new().expect("tempdir");
        let receipt = receipt_with(&[
            ("feat/x", Some("003-user-list")),
            ("feat/y", Some("003-user-list")),
        ]);
        let mut aggregator = build_learnings_aggregator(
            tmp.path().join("session-learnings.md"),
            &SupervisorConfig::default(),
            Some(&receipt),
            false,
        );

        aggregator.record_detector_message(&forward_conflict("feat-x", "feat-y"));
        aggregator.record_detector_message(&forward_conflict("feat-y", "feat-x"));
        aggregator.flush().expect("flush learnings");

        let md = std::fs::read_to_string(aggregator.file_path()).expect("learnings file written");
        assert!(
            md.contains("forward-conflict-intra-spec"),
            "the host must seed the agent -> spec mapping from the receipt, so a \
             same-spec forward conflict classifies intra-spec; got:\n{md}"
        );
        assert!(
            md.contains("003-user-list"),
            "the flushed bullet must name the spec both agents were launched from; got:\n{md}"
        );
    }

    /// No receipt means nothing to seed: the aggregator is still built and
    /// still classifies, falling back to cross-spec as it did before.
    #[test]
    fn dashboard_aggregator_without_a_receipt_falls_back_to_cross_spec() {
        let tmp = TempDir::new().expect("tempdir");
        let mut aggregator = build_learnings_aggregator(
            tmp.path().join("session-learnings.md"),
            &SupervisorConfig::default(),
            None,
            false,
        );

        aggregator.record_detector_message(&forward_conflict("feat-x", "feat-y"));
        aggregator.record_detector_message(&forward_conflict("feat-y", "feat-x"));
        aggregator.flush().expect("flush learnings");

        let md = std::fs::read_to_string(aggregator.file_path()).expect("learnings file written");
        assert!(
            !md.contains("forward-conflict-intra-spec"),
            "with no receipt there is no mapping, so nothing may classify intra-spec; got:\n{md}"
        );
    }

    /// The host's event record follows `[logging]`: none when it is disabled,
    /// and with it enabled, the saved session's record `events.jsonl` once
    /// the session is saved (a fresh launch saves it after the host starts).
    #[test]
    fn event_record_path_comes_from_the_saved_session_when_logging_is_on() {
        let dir = TempDir::new().expect("tempdir");
        let repo = TempDir::new().expect("repo");
        let name = crate::domain::SessionName::from_recorded("paw-repo".to_string());
        let on = config::LoggingConfig {
            enabled: true,
            ..Default::default()
        };

        assert!(event_record_resolver(None, &name, repo.path(), dir.path()).is_none());
        assert!(
            event_record_resolver(
                Some(&config::LoggingConfig::default()),
                &name,
                repo.path(),
                dir.path()
            )
            .is_none()
        );

        let resolve =
            event_record_resolver(Some(&on), &name, repo.path(), dir.path()).expect("logging on");
        assert_eq!(resolve(), None, "no saved session yet");

        let mut receipt = receipt_with(&[("feat/x", None)]);
        receipt.repo_path = repo.path().to_path_buf();
        session::save_session_in(&receipt, dir.path()).expect("save");
        assert_eq!(
            resolve(),
            Some(
                repo.path()
                    .join(".git-paw/logs/paw-repo-19700101T000000Z/events.jsonl")
            )
        );
    }

    /// A receipt with the host's session name but another repository's path
    /// is not the host's: it seeds nothing.
    #[test]
    fn a_same_named_receipt_of_another_repository_is_ignored() {
        let dir = TempDir::new().expect("tempdir");
        let ours = TempDir::new().expect("our repo");
        let theirs = TempDir::new().expect("their repo");
        let mut receipt = receipt_with(&[("feat/x", None)]);
        receipt.repo_path = theirs.path().to_path_buf();
        session::save_session_in(&receipt, dir.path()).expect("save");

        assert!(
            saved_session_for(
                &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
                ours.path(),
                dir.path()
            )
            .expect("load")
            .is_none()
        );
        assert!(
            saved_session_for(
                &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
                theirs.path(),
                dir.path()
            )
            .expect("load")
            .is_some()
        );
    }

    /// A saved receipt yields one watch target per worktree, keyed by the
    /// slugified branch; no receipt yields none.
    #[test]
    fn watch_targets_come_from_the_saved_receipt_only() {
        let receipt = receipt_with(&[("feat/x", None), ("feat/y", Some("003"))]);
        let targets = watch_targets_of(Some(&receipt));
        let ids: Vec<&str> = targets.iter().map(|t| t.agent_id.as_str()).collect();
        assert_eq!(ids, ["feat-x", "feat-y"]);
        assert!(watch_targets_of(None).is_empty());
    }

    /// broker-runtime "Host enforces the launcher's credential": the hand-off
    /// wins, and it is consumed.
    #[test]
    fn host_takes_the_handoff_credential_and_consumes_it() {
        let dir = TempDir::new().expect("tempdir");
        let mut saved = receipt_with(&[]);
        saved.broker_authority = Some("old".to_string());
        session::write_authority_handoff_in(
            &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
            "handed",
            dir.path(),
        )
        .unwrap();

        let got = resolve_authority(
            &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
            Some(&mut saved),
            dir.path(),
        )
        .unwrap();
        assert_eq!(got.as_deref(), Some("handed"));
        assert_eq!(
            session::take_authority_handoff_in(
                &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
                dir.path()
            )
            .unwrap(),
            None,
            "the hand-off must be gone once the host has read it"
        );
    }

    /// With no hand-off, the host enforces the saved session's credential
    /// and does not mint or re-save.
    #[test]
    fn host_loads_the_saved_credential_without_backfilling() {
        let dir = TempDir::new().expect("tempdir");
        let mut saved = receipt_with(&[]);
        saved.broker_authority = Some("saved".to_string());

        let got = resolve_authority(
            &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
            Some(&mut saved),
            dir.path(),
        )
        .unwrap();
        assert_eq!(got.as_deref(), Some("saved"));
        assert!(
            session::load_session_from(
                &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
                dir.path()
            )
            .unwrap()
            .is_none(),
            "a session that already has a credential is not re-saved"
        );
    }

    /// broker-runtime "A session without a credential gains one": minted,
    /// persisted (owner-only) before serving, and enforced.
    #[test]
    fn host_backfills_a_session_saved_without_a_credential() {
        let dir = TempDir::new().expect("tempdir");
        let mut saved = receipt_with(&[]);
        session::save_session_in(&saved, dir.path()).unwrap();

        let got = resolve_authority(
            &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
            Some(&mut saved),
            dir.path(),
        )
        .unwrap()
        .expect("a back-filled credential");
        assert_eq!(got.len(), 64);
        let reloaded = session::load_session_from(
            &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
            dir.path(),
        )
        .unwrap()
        .expect("receipt");
        assert_eq!(reloaded.broker_authority.as_deref(), Some(got.as_str()));
    }

    /// No hand-off and no saved session: no credential, so the broker fails
    /// closed — and nothing is minted.
    #[test]
    fn host_without_handoff_or_session_has_no_credential() {
        let dir = TempDir::new().expect("tempdir");
        assert_eq!(
            resolve_authority(
                &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
                None,
                dir.path()
            )
            .unwrap(),
            None
        );
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }

    /// A receipt holding an empty credential is back-filled like one with
    /// none.
    #[test]
    fn host_backfills_an_empty_saved_credential() {
        let dir = TempDir::new().expect("tempdir");
        let mut saved = receipt_with(&[]);
        saved.broker_authority = Some(String::new());
        session::save_session_in(&saved, dir.path()).unwrap();
        let got = resolve_authority(
            &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
            Some(&mut saved),
            dir.path(),
        )
        .unwrap()
        .expect("a back-filled credential");
        assert_eq!(got.len(), 64);
        let on_disk = session::load_session_from(
            &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
            dir.path(),
        )
        .unwrap()
        .expect("receipt");
        assert_eq!(
            on_disk.broker_authority.as_deref(),
            Some(got.as_str()),
            "the back-filled credential is persisted"
        );
    }

    /// A back-fill racing another host's adopts the credential that host
    /// already saved instead of minting a second one, so the host and the
    /// receipt agree.
    #[test]
    fn backfill_adopts_a_credential_another_host_saved() {
        let dir = TempDir::new().expect("tempdir");
        // What this host loaded before the other host back-filled.
        let mut stale = receipt_with(&[]);
        // The receipt on disk after the other host's back-fill.
        let mut other = receipt_with(&[]);
        other.broker_authority = Some("other-host".to_string());
        session::save_session_in(&other, dir.path()).unwrap();

        let got = resolve_authority(
            &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
            Some(&mut stale),
            dir.path(),
        )
        .unwrap();
        assert_eq!(got.as_deref(), Some("other-host"));
        let on_disk = session::load_session_from(
            &crate::domain::SessionName::from_recorded("paw-repo".to_string()),
            dir.path(),
        )
        .unwrap()
        .expect("receipt");
        assert_eq!(on_disk.broker_authority.as_deref(), Some("other-host"));
    }

    /// A broker state with a 60 s stall threshold, last progress five minutes
    /// ago, and `feat-x` (claude) registered with a pane owned by `worktree`
    /// on the fake backend, whose successive captures are `screens`.
    fn busy_wave_fixture(
        worktree: &Path,
        screens: &[Option<&str>],
    ) -> (broker::BrokerState, crate::terminal::fake::FakeBackend) {
        let state = broker::BrokerState::new(None);
        state.set_wave_stall_seconds(60);
        state.set_last_progress_unix_secs(now_unix_secs() - 300);
        state.register_watch_target(&broker::WatchTarget {
            agent_id: "feat-x".to_string(),
            cli: "claude".to_string(),
            worktree_path: worktree.to_path_buf(),
            ..Default::default()
        });
        let backend = crate::terminal::fake::FakeBackend::new();
        let surface = backend.add_surface("paw-test", 1, Some(worktree));
        backend.script_screens(&surface, screens);
        (state, backend)
    }

    /// Samples the fixture's panes `sweeps` times, recording each sweep.
    fn sample_sweeps(
        state: &broker::BrokerState,
        backend: &crate::terminal::fake::FakeBackend,
        sweeps: usize,
    ) {
        let session = SessionName::from_recorded("paw-test".to_string());
        let mut sampler = PaneActivitySampler::default();
        for _ in 0..sweeps {
            let targets = sample_targets(state, &std::collections::HashMap::new());
            let active = sampler.sample(backend, &session, &targets);
            state.record_pane_activity(active, now_unix_secs());
        }
    }

    /// Scenario: A long silent turn is busy, not stalled.
    #[test]
    fn a_changing_mid_response_pane_keeps_the_wave_from_stalling() {
        let tmp = TempDir::new().expect("tempdir");
        let (state, backend) = busy_wave_fixture(
            tmp.path(),
            &[
                Some("Reading src/lib.rs\n esc to interrupt"),
                Some("Running cargo test\n esc to interrupt"),
            ],
        );

        sample_sweeps(&state, &backend, 2);

        let wave = state.wave_status();
        assert!(!wave.stalled, "{wave:?}");
        assert!(wave.idle_seconds >= 300, "{wave:?}");
        assert_eq!(wave.busy_agents, vec!["feat-x".to_string()]);
        assert!(wave.last_activity_unix_secs.is_some());
    }

    /// Scenario: A frozen pane still stalls.
    #[test]
    fn a_static_mid_response_pane_still_stalls() {
        let tmp = TempDir::new().expect("tempdir");
        let (state, backend) =
            busy_wave_fixture(tmp.path(), &[Some("Thinking\n esc to interrupt")]);

        sample_sweeps(&state, &backend, 3);

        let wave = state.wave_status();
        assert!(wave.stalled, "{wave:?}");
        assert!(wave.busy_agents.is_empty(), "{wave:?}");
        assert_eq!(wave.last_activity_unix_secs, None);
    }

    /// A hung stream keeps ticking its spinner glyph and elapsed timer; a
    /// screen that differs only there is not activity.
    #[test]
    fn a_ticking_spinner_on_a_hung_stream_still_stalls() {
        let tmp = TempDir::new().expect("tempdir");
        let (state, backend) = busy_wave_fixture(
            tmp.path(),
            &[
                Some(
                    "Edited src/lib.rs\n\u{273d} Stewing\u{2026} (6s \u{b7} \u{2193} 321 tokens)\n esc to interrupt",
                ),
                Some(
                    "Edited src/lib.rs\n\u{273b} Stewing\u{2026} (19s \u{b7} \u{2193} 321 tokens)\n esc to interrupt",
                ),
                Some(
                    "Edited src/lib.rs\n\u{2722} Stewing\u{2026} (1m 4s \u{b7} \u{2193} 321 tokens)\n esc to interrupt",
                ),
            ],
        );

        sample_sweeps(&state, &backend, 3);

        let wave = state.wave_status();
        assert!(wave.stalled, "{wave:?}");
        assert!(wave.busy_agents.is_empty(), "{wave:?}");
    }

    /// A pane that changes at its idle input box is not mid-response, so it
    /// is not activity.
    #[test]
    fn a_changing_idle_pane_is_not_activity() {
        let tmp = TempDir::new().expect("tempdir");
        let (state, backend) =
            busy_wave_fixture(tmp.path(), &[Some("done\n> "), Some("done again\n> ")]);

        sample_sweeps(&state, &backend, 2);

        let wave = state.wave_status();
        assert!(wave.stalled, "{wave:?}");
        assert!(wave.busy_agents.is_empty(), "{wave:?}");
    }
}
