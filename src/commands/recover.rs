//! `git paw start` recovery path — rebuilds the tmux session from saved
//! `session.json` state when the session is stopped or stale. Recovery never
//! attaches the terminal; the caller does, from the launch outcome.

use std::collections::HashMap;
use std::path::Path;

use crate::agent_cli::{CliProfile, LaunchSession, resolve_for_launch};
use crate::broker;
use crate::config::{self, ApprovalLevel, CustomCli, PawConfig, SupervisorConfig};
use crate::error::PawError;
use crate::session::store::SessionStore;
use crate::session::{self, Session, SessionMode, SessionStatus, WorktreeEntry};
use crate::surface::SessionLayout;
use crate::terminal::tmux::TmuxBackend;
use crate::terminal::{SessionPlan, SurfaceSpec, TerminalBackend};
use crate::tmux;

use super::entry_points::PendingEntryPoint;
use super::helpers::{
    dashboard_command, launch_session, start_broker_host, warn_if_broker_is_exposed,
};
use super::launch::{LaunchOutcome, LaunchWarnings};
use super::resume_summary::{self, Resume};
use super::{CommandContext, Output};

/// Asks the CLI family whether `entry`'s recorded conversation exists
/// (`cli-provider`); `None` when the entry has no id or the family cannot
/// tell.
pub(crate) type ConversationProbe<'a> = &'a dyn Fn(&CliProfile, &WorktreeEntry) -> Option<bool>;

/// The production [`ConversationProbe`]: the family's own records.
pub(crate) fn probe_conversation(profile: &CliProfile, entry: &WorktreeEntry) -> Option<bool> {
    let id = entry.cli_session_id.as_deref()?;
    profile.conversation_exists(id, entry.worktree_path.as_path())
}

/// One worker as recovery relaunches it.
#[derive(Debug, Clone)]
pub(crate) struct WorkerRelaunch {
    /// The worker's branch.
    pub(crate) branch: String,
    /// The CLI identity the readiness gate resolves its markers from.
    pub(crate) cli_id: String,
    /// The resolved CLI, for its settle delay and boot block.
    pub(crate) profile: CliProfile,
    /// The pane command recovery launches.
    pub(crate) command: String,
    /// Whether the pane resumes the recorded conversation.
    pub(crate) resumed: bool,
    /// The id recovery assigned a fresh launch, to record in place of the
    /// old one.
    pub(crate) assigned_id: Option<String>,
    /// A resumed pane's fresh command and its id: what the readiness gate
    /// relaunches when the resume exits (`session-state`, "A resume whose CLI
    /// exits falls back to a fresh launch once").
    pub(crate) fallback: Option<(String, Option<String>)>,
    /// The approval level the worker relaunches at, which decides whether
    /// the mode it starts in is checked.
    pub(crate) approval: ApprovalLevel,
    /// Whether the relaunch attaches git-paw's MCP server, which picks the
    /// boot block's form.
    pub(crate) mcp_attached: bool,
}

impl WorkerRelaunch {
    /// How the resume summary reports this worker.
    pub(crate) fn resume(&self, entry: &WorktreeEntry) -> Resume {
        match (self.resumed, entry.cli_session_id.as_deref()) {
            (true, Some(id)) => Resume::Session(id.to_string()),
            _ => Resume::Fresh,
        }
    }
}

/// Plans how recovery relaunches `entry`: the [`resume_decision`] over the
/// probe's answer and the entry's marker, the pane command it implies, and a
/// resumed pane's fresh fallback.
///
/// An entry recording a worker profile relaunches as that profile, resolved
/// from the current `profiles` (its CLI, `args` and approval level, the
/// profile's level replacing `approval`). A recorded profile that no longer
/// exists, or is no longer a worker profile, relaunches with the recorded CLI
/// at `approval` after one warning naming the branch and the profile.
///
/// # Errors
///
/// Refuses an ambiguous PATH shim, or fails to generate a session id.
#[allow(clippy::too_many_arguments)]
fn cli_command_for_recovery<S: std::hash::BuildHasher>(
    entry: &WorktreeEntry,
    approval: ApprovalLevel,
    clis: &HashMap<String, CustomCli, S>,
    profiles: &std::collections::BTreeMap<crate::config::ProfileName, crate::config::ProfileEntry>,
    repo_root: &Path,
    probe: ConversationProbe<'_>,
    warnings: &mut LaunchWarnings,
    out: &mut dyn Output,
) -> Result<WorkerRelaunch, PawError> {
    let (worker, warning) = crate::worker::WorkerLaunch::recorded(
        &entry.branch,
        &entry.cli,
        entry.profile.as_deref(),
        profiles,
        approval,
    );
    if let Some(warning) = warning {
        out.warn(&warning);
    }
    let resolved = resolve_for_launch(&worker.cli, clis, &worker.approval, repo_root)?
        .with_profile_args(worker.profile_args.as_deref());
    let profile = warnings.admit(resolved, out);
    let fresh = |assign: bool| -> Result<(String, Option<String>), PawError> {
        let id = assign.then(crate::random::generate_uuid_v4).transpose()?;
        let session = id
            .as_deref()
            .map_or(LaunchSession::None, LaunchSession::Assign);
        Ok((profile.launch_command(&worker.approval, session), id))
    };
    let decision = resume_decision(entry, &profile, probe(&profile, entry));
    let (command, resumed, assigned_id, fallback) = match &decision {
        ResumeDecision::Resume(id) => {
            let command = profile.launch_command(&worker.approval, LaunchSession::Resume(id));
            let fallback = fresh(profile.session_id_args("").is_some())?;
            (command, true, None, Some(fallback))
        }
        ResumeDecision::FreshAssign => {
            let (command, id) = fresh(true)?;
            (command, false, id, None)
        }
        ResumeDecision::FreshNone => (fresh(false)?.0, false, None, None),
    };
    Ok(WorkerRelaunch {
        branch: entry.branch.clone(),
        cli_id: worker.cli.clone(),
        profile,
        command,
        resumed,
        assigned_id,
        fallback,
        approval: worker.approval,
        mcp_attached: worker.mcp_attached,
    })
}

/// How recovery relaunches one worker (`session-state`, "Recovery decides
/// from the CLI's answer, then the marker").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResumeDecision {
    /// Resume the recorded conversation with this id.
    Resume(String),
    /// Launch fresh under a newly assigned session id.
    FreshAssign,
    /// Launch fresh without any session arguments.
    FreshNone,
}

/// Decides how recovery relaunches `entry` with `cli_profile`, given the CLI
/// family's answer `probe` to whether the recorded conversation exists.
///
/// No recorded id, an id that is not a plain id (the session file was
/// edited; it would be typed into a shell), or no resume template launches
/// fresh as before. Otherwise it resumes unless the conversation is known not
/// to have started: the probe answers absent and the `conversation_started`
/// marker does not say it started, or the probe cannot tell and the marker
/// says it never started. A probe answering absent for a conversation the
/// marker says started still resumes: the CLI may keep it in a config
/// directory the probe does not search, and a resume that fails falls back
/// once. A fresh launch takes a new id when the CLI has a session-id
/// template.
pub(crate) fn resume_decision(
    entry: &WorktreeEntry,
    cli_profile: &CliProfile,
    probe: Option<bool>,
) -> ResumeDecision {
    let fresh = || {
        if cli_profile.session_id_args("").is_some() {
            ResumeDecision::FreshAssign
        } else {
            ResumeDecision::FreshNone
        }
    };
    let Some(id) = entry.cli_session_id.as_deref() else {
        return ResumeDecision::FreshNone;
    };
    if !crate::agent_cli::usage::is_plain_session_id(id) {
        return fresh();
    }
    if cli_profile.resume_args(id).is_none() {
        return ResumeDecision::FreshNone;
    }
    match (probe, entry.conversation_started) {
        (Some(false), None | Some(false)) | (None, Some(false)) => fresh(),
        _ => ResumeDecision::Resume(id.to_string()),
    }
}

/// Options for [`recover`].
#[derive(Debug, Clone)]
pub struct RecoverOptions {
    /// The stopped session's receipt.
    pub session: Session,
}

/// Recovers the repository's stopped session from its saved receipt. Never
/// attaches: the outcome names the rebuilt session for the caller to attach
/// to.
///
/// # Errors
///
/// Returns an error when tmux is missing, the config cannot be loaded, the
/// recorded broker port is held by another repository, or the session cannot
/// be rebuilt or saved.
pub fn recover(
    ctx: &CommandContext,
    opts: RecoverOptions,
    out: &mut dyn Output,
) -> Result<LaunchOutcome, PawError> {
    let RecoverOptions { session } = opts;
    let recovered = recover_session_detached(ctx.repo_root(), &session, out)?;
    let resume =
        resume_summary::probe_resume_facts(ctx.repo_root(), &session.worktrees, &recovered.resumes);
    Ok(LaunchOutcome::Attach {
        session_name: recovered.session_name,
        resume,
    })
}

/// A session [`recover_session_detached`] rebuilt.
#[derive(Debug)]
pub(crate) struct Recovered {
    /// The rebuilt tmux session.
    pub(crate) session_name: crate::domain::SessionName,
    /// How each recorded agent was relaunched, in receipt order.
    pub(crate) resumes: Vec<Resume>,
}

/// Recovers a stopped/stale session by recreating the tmux session from saved
/// state, and returns the rebuilt session once it is up. It never
/// attaches the terminal: `git paw start` attaches from the launch outcome,
/// and an unattended re-attach binds a drive loop to the session instead —
/// the recovery itself stays one implementation.
///
/// # Errors
///
/// Returns an error when tmux is missing, the recorded broker port is held by
/// another repository, or the session cannot be rebuilt or saved. A worker
/// relaunched at `auto` that started in another mode stops the session again
/// and fails the recovery, as a fresh `git paw start` would.
#[allow(clippy::too_many_lines)]
pub(crate) fn recover_session_detached(
    repo_root: &Path,
    existing: &Session,
    out: &mut dyn Output,
) -> Result<Recovered, PawError> {
    tmux::ensure_tmux_installed()?;
    // No verification survives the session it ran in; a freeze marker left by
    // the stopped orchestrator would block its worker for good.
    crate::freeze::clear_stale_freezes(
        existing.worktrees.iter().map(|w| w.worktree_path.as_path()),
    );
    // Shared by `start`, the orchestrator and `recover`; the command emits the
    // config's warnings, not this helper.
    let config = config::load_config(repo_root, None)?.discard_warnings();
    let mouse = config.mouse.unwrap_or(true);

    // Detect supervisor mode: explicit marker on the saved session wins; if
    // missing AND config currently has supervisor enabled, this is a v0.4
    // session being recovered with v0.5 layout — warn and proceed.
    let supervisor_enabled_in_config = config.coordinated_by_default();
    let mode = if existing.mode == SessionMode::Coordinated {
        SessionMode::Coordinated
    } else if supervisor_enabled_in_config {
        out.warn(&format!(
            "warning: session '{}' was created with a v0.4 layout but coordinated mode is the default \
             in current config — rebuilding with v0.5 supervisor-as-pane layout.",
            existing.session_name
        ));
        SessionMode::Coordinated
    } else {
        SessionMode::Bare
    };

    let broker_url = existing
        .broker_port
        .zip(existing.broker_bind.as_ref())
        .map(|(port, bind)| format!("http://{}:{port}", config::client_host(bind)));

    // Recovery rebuilds the agent panes with `GIT_PAW_BROKER_URL` built from
    // the SAVED broker fields, which can differ from the current config when
    // `[broker] port` changed since the session was saved. Probe the port the
    // agents will actually be handed, not the configured one — checking the
    // wrong port would let the clash `start` refuses up front slip
    // through here.
    let recovery_broker_config = recovery_broker_config(existing, &config.broker);
    broker::ensure_port_free_for_repo(&recovery_broker_config, repo_root)?;

    // Tear down any stale tmux session of this name before rebuilding so the
    // recovery starts from a clean `new-session`. A half-built session left
    // by a prior crashed/aborted launch would otherwise let the rebuild's
    // `split-window` commands accumulate panes on top of it, overflowing the
    // window (W2-3: a 4-worktree recovery produced 10-11 panes and
    // `no space for new pane`). Killing a non-existent session is a no-op here.
    let backend = TmuxBackend::new();
    if backend
        .session_alive(&existing.session_name)
        .unwrap_or(false)
        && let Err(e) = backend.close_session(&existing.session_name)
    {
        out.warn(&format!(
            "warning: could not tear down stale tmux session '{}' before recovery: {e}",
            existing.session_name
        ));
    }

    // No `[supervisor]` section is required for this to apply — a bare
    // (non-supervisor) recovery has none at all, so the level falls back to
    // `SupervisorConfig`'s default (`agent_approval = "auto"`), exactly as
    // `start` and `add` do.
    let default_sup = SupervisorConfig::default();
    let bare_approval = config
        .supervisor
        .as_ref()
        .unwrap_or(&default_sup)
        .worker_approval();

    let (plan, layout, relaunches) = match mode {
        SessionMode::Coordinated => recover_supervisor_session(
            repo_root,
            existing,
            &config,
            broker_url.as_deref(),
            mouse,
            &probe_conversation,
            out,
        )?,
        SessionMode::Bare => recover_bare_session(
            repo_root,
            existing,
            broker_url.as_deref(),
            mouse,
            config.border_affordances_enabled(),
            bare_approval,
            &config.clis,
            &config.profiles,
            &probe_conversation,
            out,
        )?,
    };

    // Update session status + record the resolved mode.
    let mut updated = existing.clone();
    updated.status = SessionStatus::Active;
    updated.mode = mode;
    // Record the dashboard index of the layout just rebuilt — `Some(0)` for
    // every supervised recovery, including one of a session an earlier binary
    // saved with its dashboard at pane 1 (design D6).
    updated.dashboard_pane = layout.recorded_dashboard_pane();
    // Recovery REBUILDS the window, so whatever layout the stopped session was
    // saved with, what is live now is the agent grid — including a bare session
    // an earlier binary saved with the whole-window tiled layout, which is how
    // such a session becomes hot-attachable again.
    updated.layout = layout.recorded_pane_layout();
    // Re-stamp the broker log path. A session saved by a git-paw that used a
    // single shared `broker.log` would otherwise have the dashboard write the
    // per-session name while purge deleted the old one, orphaning a log.
    updated.broker_log_path = restamped_broker_log_path(&updated)?;
    // Save BEFORE the broker host starts: the host seeds its agents from the
    // saved receipt, and the dashboard resolves the broker URL from it.
    let store = SessionStore::open()?;
    store.update(&updated.session_name, |s| {
        apply_recovered_fields(s, &updated);
        Ok(())
    })?;

    // A recovery rebuilds the session, broker and all, so it is a launch for
    // the purposes of the exposure warning — and it is the common path after a
    // reboot or a tmux crash. The broker host's own copy lands in its detached
    // service surface, where nobody reads it, so warn here, before the host
    // comes up.
    // Judged on the address the host will bind — the saved one — not the
    // current config's.
    warn_if_broker_is_exposed(&recovery_broker_config, out);

    // Rebuild the session, capture every recreated agent into the session's
    // existing record (its name comes from the saved start time, so recovery
    // appends to the captures of the run it recovers), and even each agent
    // row's width, as a fresh start does (design D4). Recovery never prunes.
    let record = crate::logging::SessionRecord::for_session(config.logging.as_ref(), &updated);
    launch_session(&backend, &plan, &layout, record.as_ref(), out)?;
    if let Some(record) = record.as_ref()
        && let Err(e) = record.ensure_manifest(
            &updated,
            &super::helpers::head_commit,
            std::time::SystemTime::now(),
        )
    {
        out.warn(&format!(
            "warning: session record manifest not written: {e}"
        ));
    }

    // Recreate the broker host in its service surface, with the session name
    // and the re-stamped log path; it seeds its watch targets and agent ->
    // spec mapping from the receipt saved above.
    if let (true, Some(log_path)) = (
        recovery_broker_config.enabled,
        updated.broker_log_path.as_ref(),
    ) {
        // A host that fails leaves no live session recorded `Active` with no
        // broker: close what was rebuilt and restore the receipt as it was,
        // so the next `git paw start` recovers again.
        if let Err(e) = start_broker_host(
            &backend,
            &plan.name,
            repo_root,
            &recovery_broker_config,
            log_path,
            updated.broker_authority.as_deref(),
        ) {
            let _ = backend.close_session(&plan.name);
            store.update(&existing.session_name, |s| {
                apply_recovered_fields(s, existing);
                Ok(())
            })?;
            return Err(e);
        }
    }

    // Rewrite the per-repo discovery file `sweep.sh` reads. Recovery REBUILDS
    // the layout, so a file written by the original launch records pane
    // indices that no longer describe the live session (and a session recovered
    // after the file was removed has none at all) — `session-state` requires
    // every path that creates or rebuilds the session's panes to (re)write it.
    // The offsets come from the layout just rebuilt above.
    // Written under the session lock from the file as saved, so it never
    // disagrees with the session file.
    // The same update records the ids recovery assigned to the workers it
    // relaunched fresh, now that their panes run under them.
    store.update_then(
        &updated.session_name,
        |s| {
            record_assigned_ids(s, &relaunches);
            Ok(())
        },
        |saved| {
            super::launch::write_repo_discovery_file(
                repo_root,
                &plan.name,
                &saved.worktrees,
                layout.first_agent_index(),
                out,
            );
        },
    )?;

    // Every pane is up: gate each worker and send it what a relaunched
    // worker needs, a resume message or its launch prompt.
    let delivered = deliver_recovery_messages(
        &backend,
        &store,
        &plan.name,
        &existing.worktrees,
        &relaunches,
        &RecoveryMessages::from_config(
            &config,
            repo_root,
            recovery_broker_config
                .enabled
                .then(|| recovery_broker_config.url()),
            mode,
        ),
        out,
    );
    if let Some(e) = delivered.wrong_mode {
        super::launch::stop_launched_session(&backend, &store, repo_root, &plan.name, out);
        return Err(e);
    }
    let resumes = relaunches
        .iter()
        .zip(&existing.worktrees)
        .map(|(r, entry)| {
            if delivered.fell_back.contains(&r.branch) {
                Resume::Fresh
            } else {
                r.resume(entry)
            }
        })
        .collect();

    Ok(Recovered {
        session_name: plan.name,
        resumes,
    })
}

/// The broker log path a recovered session records: the per-session name
/// when it has a broker, whatever name an earlier git-paw saved (a single
/// shared `broker.log` would otherwise leave the dashboard writing one file
/// and purge deleting another); none without a broker.
fn restamped_broker_log_path(session: &Session) -> Result<Option<std::path::PathBuf>, PawError> {
    session
        .broker_port
        .map(|_| session::broker_log_path(&session.session_name))
        .transpose()
}

/// The broker a recovery rebuilds: the SAVED port and bind when the session
/// recorded a broker, whatever the current config says (it may have changed
/// port or disabled the broker since); otherwise none, since the rebuilt
/// panes get no broker URL and there is nothing to serve or clash over.
pub(crate) fn recovery_broker_config(
    existing: &Session,
    current: &config::BrokerConfig,
) -> config::BrokerConfig {
    match (existing.broker_port, existing.broker_bind.as_ref()) {
        (Some(port), Some(bind)) => config::BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: bind.clone(),
            ..current.clone()
        },
        _ => config::BrokerConfig {
            enabled: false,
            ..current.clone()
        },
    }
}

/// The bundled message a resumed worker receives (`[workers] resume_message`
/// replaces it).
pub(crate) const RESUME_NUDGE: &str = include_str!("../../assets/resume-nudge.md");

/// What recovery sends a relaunched worker, resolved from config once.
pub(crate) struct RecoveryMessages {
    /// The message for a resumed worker; `None` when
    /// `[workers] resume_nudge = false`.
    pub(crate) resume: Option<String>,
    /// The broker URL a launch prompt's boot block names; `None` without a
    /// broker, which leaves the boot block out.
    broker_url: Option<String>,
    /// The specs a launch prompt's task prose is looked up in by `spec_id`.
    specs: Vec<crate::specs::SpecEntry>,
    /// The `[clis]` table the readiness gate resolves markers against.
    clis: HashMap<String, CustomCli>,
    /// Whether the session is bare: a plain `git paw start` there only
    /// pre-fills a task-less worker's prompt for the human to finish.
    bare: bool,
    /// How long delivery reads the workers' screens for the mode they
    /// started in, across all of them at once.
    mode_budget: std::time::Duration,
}

/// The launch prompt a worker relaunched fresh receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchPrompt {
    /// The prompt text.
    pub(crate) text: String,
    /// The workflow entry point submitted after it, if any.
    pub(crate) entry_point: Option<String>,
    /// Left in the composer for the human to finish and submit, as a plain
    /// bare `git paw start` does, instead of submitted.
    pub(crate) prefill: bool,
}

impl RecoveryMessages {
    /// Resolves the messages from `config` for a session in `mode`. A spec
    /// scan that fails leaves no specs, so a rebuilt launch prompt carries the
    /// no-spec prose.
    pub(crate) fn from_config(
        config: &PawConfig,
        repo_root: &Path,
        broker_url: Option<String>,
        mode: SessionMode,
    ) -> Self {
        let default_sup = SupervisorConfig::default();
        let sup = config.supervisor.as_ref().unwrap_or(&default_sup);
        Self {
            resume: sup.resume_nudge_enabled().then(|| {
                sup.resume_message
                    .clone()
                    .unwrap_or_else(|| RESUME_NUDGE.trim_end().to_string())
            }),
            broker_url,
            specs: crate::specs::scan_specs(config, repo_root).unwrap_or_default(),
            clis: config.clis.clone(),
            bare: mode == SessionMode::Bare,
            mode_budget: super::launch::mode_check_budget(),
        }
    }

    /// The launch prompt for a worker relaunched fresh (`session-state`, "A
    /// worker relaunched fresh receives its launch prompt"):
    ///
    /// - the held prompt, with its entry point, when there is one;
    /// - in a bare session, for a worker with no spec, what a plain
    ///   `git paw start` pre-fills: the boot block and the worktree rule, left
    ///   unsubmitted, since the task is the human's to type;
    /// - otherwise the boot block, the task prose of the entry's spec (the
    ///   no-spec prose when it no longer resolves) and the worktree rule.
    pub(crate) fn launch_prompt(
        &self,
        entry: &WorktreeEntry,
        profile: &CliProfile,
        mcp_attached: bool,
    ) -> LaunchPrompt {
        if let Some(held) = &entry.pending_boot_prompt {
            return LaunchPrompt {
                text: held.clone(),
                entry_point: entry.pending_entry_point.clone(),
                prefill: false,
            };
        }
        let boot_block = self
            .broker_url
            .as_deref()
            .map(|url| crate::skills::build_boot_block(&entry.branch, url, profile, mcp_attached));
        let root = entry.worktree_path.as_path();
        if self.bare && entry.spec_id.is_none() {
            return LaunchPrompt {
                text: super::launch::compose_launch_prompt(boot_block.as_deref(), None, root),
                entry_point: None,
                prefill: true,
            };
        }
        let spec = entry
            .spec_id
            .as_deref()
            .and_then(|id| self.specs.iter().find(|s| s.id == id));
        let task = super::launch::build_task_prompt(spec);
        LaunchPrompt {
            text: super::launch::compose_launch_prompt(
                boot_block.as_deref(),
                Some(&task.prose),
                root,
            ),
            entry_point: task.entry_point,
            prefill: false,
        }
    }
}

/// What [`deliver_recovery_messages`] did.
#[derive(Debug, Default)]
pub(crate) struct Delivered {
    /// Branches whose resume exited and were relaunched fresh.
    pub(crate) fell_back: Vec<String>,
    /// Workers relaunched at `auto` that started in another mode, as the
    /// error the launch fails with; they were sent nothing.
    pub(crate) wrong_mode: Option<PawError>,
}

/// Gates each relaunched worker's pane and sends it its message: the resume
/// message to a resumed worker, the launch prompt to one relaunched fresh. A
/// resumed pane whose CLI exited is relaunched once fresh by the gate, with
/// its new id recorded and a warning naming the branch, and then gets the
/// launch prompt.
///
/// Only a pane resolved live as owned by the worker's worktree and passing
/// the gate is typed into: a pane the gate gave up on that is still a bare
/// shell is not, since each line typed would run as a shell command. The
/// others are named in one warning, and a launch prompt that was not
/// delivered stays held in the session file (`session-state`, "Recovery
/// messages reach only a ready pane"). Never fails: what could not be
/// recorded is warned about.
#[allow(clippy::too_many_lines)]
pub(crate) fn deliver_recovery_messages(
    backend: &dyn TerminalBackend,
    store: &SessionStore,
    session: &crate::domain::SessionName,
    entries: &[WorktreeEntry],
    relaunches: &[WorkerRelaunch],
    messages: &RecoveryMessages,
    out: &mut dyn Output,
) -> Delivered {
    let mut delivered = Delivered::default();
    let mut record = DeliveryRecord::default();
    let mut blocked: Vec<String> = Vec::new();
    let mut entry_points: Vec<PendingEntryPoint> = Vec::new();
    let mut mode_check = super::launch::AutoModeCheck::with_budget(messages.mode_budget);

    for (entry, r) in entries.iter().zip(relaunches) {
        let launch = messages.launch_prompt(entry, &r.profile, r.mcp_attached);
        let keep_held = |record: &mut DeliveryRecord| {
            if entry.pending_boot_prompt.is_none() && !launch.prefill {
                record.held.push((
                    r.branch.clone(),
                    launch.text.clone(),
                    launch.entry_point.clone(),
                ));
            }
        };
        let Some(pane) =
            super::start::position_owned_by(backend, session, entry.worktree_path.as_path())
        else {
            blocked.push(format!("  {}: pane not found", r.branch));
            if !r.resumed {
                keep_held(&mut record);
            }
            continue;
        };
        let relaunch_command = r.fallback.as_ref().map_or(r.command.as_str(), |(c, _)| c);
        let (outcome, cli_exited) = tmux::gate_pane_reporting_relaunch(
            backend,
            session,
            pane,
            &r.cli_id,
            relaunch_command,
            &messages.clis,
        );
        let fell_back = r.resumed && cli_exited;
        if fell_back {
            let id = r.fallback.as_ref().and_then(|(_, id)| id.clone());
            record.fallback_ids.push((r.branch.clone(), id));
            delivered.fell_back.push(r.branch.clone());
            out.warn(&format!(
                "warning: '{}' exited when its conversation was resumed; relaunched it fresh \
                 with a new session id",
                r.branch
            ));
        }
        let fresh = !r.resumed || fell_back;
        let unready = match outcome {
            tmux::ReadinessOutcome::DialogStuck => {
                Some("blocked on a dialog git-paw cannot answer")
            }
            tmux::ReadinessOutcome::Blocked(_) => Some("its CLI reports it is unavailable"),
            tmux::ReadinessOutcome::FellBack if still_a_shell(backend, session, pane, r) => {
                Some("its CLI exited again and left a bare shell")
            }
            _ => None,
        };
        if let Some(why) = unready {
            blocked.push(format!("  {} (pane {pane}): {why}", r.branch));
            if fresh {
                keep_held(&mut record);
            }
            continue;
        }
        // A worker at `auto` that started in another mode is sent nothing;
        // its launch prompt stays held for the next start.
        if !mode_check.check_cli(
            backend, session, pane, &r.branch, &r.profile, r.approval, out,
        ) {
            if fresh {
                keep_held(&mut record);
            }
            continue;
        }
        let delay = r.profile.submit_delay_ms();
        if fresh && launch.prefill {
            let _ = backend.prefill_text(&backend.surface_at(session, pane), &launch.text);
        } else if fresh {
            super::launch::submit_prompt_to_pane(backend, session, pane, &launch.text, delay);
            record.started.push(r.branch.clone());
            if let Some(entry_point) = launch.entry_point {
                match r.profile.compiled_prompt_profile() {
                    Ok(prompt_profile) => entry_points.push(PendingEntryPoint {
                        pane_index: pane,
                        agent_id: crate::domain::BranchName::new(&r.branch)
                            .agent_id()
                            .into_string(),
                        entry_point,
                        settle_delay_ms: delay,
                        prompt_profile,
                    }),
                    Err(e) => out.warn(&format!(
                        "warning: '{}': its workflow command was not submitted: {e}",
                        r.branch
                    )),
                }
            }
        } else if let Some(message) = &messages.resume {
            super::launch::submit_prompt_to_pane(backend, session, pane, message, delay);
        }
    }

    if !blocked.is_empty() {
        out.warn(&format!(
            "warning: {} recovered pane(s) were blocked or could not be found, so nothing was \
             typed into them; a launch prompt they did not get stays held for the next \
             `git paw start`:\n{}",
            blocked.len(),
            blocked.join("\n")
        ));
    }

    record.save(store, session, out);
    super::entry_points::submit_entry_points(backend, session, entry_points, out);
    delivered.wrong_mode = mode_check.finish().err();
    delivered
}

/// Whether the pane at `pane` shows a bare shell and nothing of `r`'s CLI,
/// re-read now.
fn still_a_shell(
    backend: &dyn TerminalBackend,
    session: &crate::domain::SessionName,
    pane: usize,
    r: &WorkerRelaunch,
) -> bool {
    runs_a_bare_shell(backend, &backend.surface_at(session, pane), &r.profile)
}

/// Whether `surface` is positively a shell with no CLI in it: its foreground
/// process is a shell, and its screen shows a shell prompt and nothing of
/// `profile`'s CLI. The process check is what rules out a live CLI whose
/// footer merely ends in a shell sigil (`Context left until auto-compact: 8%`);
/// a process that cannot be read is not a shell.
fn runs_a_bare_shell(
    backend: &dyn TerminalBackend,
    surface: &crate::terminal::SurfaceId,
    profile: &CliProfile,
) -> bool {
    backend
        .foreground_process(surface)
        .is_some_and(|command| tmux::is_shell_command(&command))
        && backend.capture_tail(surface).is_some_and(|capture| {
            tmux::classify_pane_readiness(
                &capture,
                &profile.prompt_profile(),
                profile.dialog_markers(),
            ) == tmux::PaneReadiness::BareShell
        })
}

/// Relaunches the worker `agent_id`, whose CLI exited in the pane at
/// `pane_index` while the host slept, under recovery's rules: the resume
/// decision, a new recorded id for a fresh launch, the fallback when the
/// resume exits, and the resume message or launch prompt once the pane is
/// ready (`supervisor-unattended-operation`, "After a wake the drive loop
/// re-engages idle and exited workers").
///
/// # Errors
///
/// When the config or session cannot be read, the agent is not in the
/// session, the relaunch command cannot be built or typed, or the worker
/// relaunched at `auto` started in another mode (it is sent nothing).
pub(crate) fn relaunch_exited_worker(
    backend: &dyn TerminalBackend,
    repo_root: &Path,
    session_name: &crate::domain::SessionName,
    agent_id: &str,
    pane_index: usize,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    let config = config::load_config(repo_root, None)?.discard_warnings();
    let store = SessionStore::open()?;
    let session = session::find_session_for_repo(repo_root)?
        .filter(|s| s.session_name == *session_name)
        .ok_or_else(|| PawError::SessionError(format!("no session '{session_name}'")))?;
    relaunch_worker_in(
        backend,
        repo_root,
        &config,
        &store,
        &session,
        &probe_conversation,
        agent_id,
        pane_index,
        out,
    )
}

/// [`relaunch_exited_worker`] against a loaded config, store and session.
#[allow(clippy::too_many_arguments)]
fn relaunch_worker_in(
    backend: &dyn TerminalBackend,
    repo_root: &Path,
    config: &PawConfig,
    store: &SessionStore,
    session: &Session,
    probe: ConversationProbe<'_>,
    agent_id: &str,
    pane_index: usize,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    let session_name = &session.session_name;
    let entry = session
        .worktrees
        .iter()
        .find(|w| {
            crate::domain::BranchName::new(&w.branch)
                .agent_id()
                .as_str()
                == agent_id
        })
        .cloned()
        .ok_or_else(|| {
            PawError::SessionError(format!("'{agent_id}' is not in session '{session_name}'"))
        })?;
    let default_sup = SupervisorConfig::default();
    let approval = config
        .supervisor
        .as_ref()
        .unwrap_or(&default_sup)
        .worker_approval();
    let relaunch = cli_command_for_recovery(
        &entry,
        approval,
        &config.clis,
        &config.profiles,
        repo_root,
        probe,
        &mut LaunchWarnings::default(),
        out,
    )?;
    // Re-read the pane right before typing: a CLI that came back since the
    // drive loop looked must not get a command line in its composer.
    let surface = backend.surface_at(session_name, pane_index);
    if !runs_a_bare_shell(backend, &surface, &relaunch.profile) {
        return Err(PawError::TmuxError(format!(
            "'{}' is no longer at a shell prompt, so it was not relaunched",
            entry.branch
        )));
    }
    backend.relaunch_surface(&surface, &relaunch.command)?;
    let relaunches = [relaunch];
    if relaunches[0].assigned_id.is_some() {
        store.update(session_name, |s| {
            record_assigned_ids(s, &relaunches);
            Ok(())
        })?;
    }
    let broker_url = session
        .broker_port
        .zip(session.broker_bind.as_ref())
        .map(|(port, bind)| format!("http://{}:{port}", config::client_host(bind)));
    let delivered = deliver_recovery_messages(
        backend,
        store,
        session_name,
        &[entry],
        &relaunches,
        &RecoveryMessages::from_config(config, repo_root, broker_url, session.mode),
        out,
    );
    delivered.wrong_mode.map_or(Ok(()), Err)
}

/// What recovery's delivery changes in the session file.
#[derive(Debug, Default)]
struct DeliveryRecord {
    /// A fallen-back worker's branch and the id of its fresh launch.
    fallback_ids: Vec<(String, Option<String>)>,
    /// Branches whose launch prompt was submitted.
    started: Vec<String>,
    /// Branches whose rebuilt launch prompt was not delivered, with it and
    /// its entry point, to hold.
    held: Vec<(String, String, Option<String>)>,
}

impl DeliveryRecord {
    /// Applies the record in one session-store update, after every gate.
    fn save(
        &self,
        store: &SessionStore,
        session: &crate::domain::SessionName,
        out: &mut dyn Output,
    ) {
        if self.fallback_ids.is_empty() && self.started.is_empty() && self.held.is_empty() {
            return;
        }
        let result = store.update(session, |s| {
            for wt in &mut s.worktrees {
                if let Some((_, id)) = self.fallback_ids.iter().find(|(b, _)| *b == wt.branch) {
                    wt.cli_session_id.clone_from(id);
                    wt.conversation_started = id.as_ref().map(|_| false);
                }
                if self.started.contains(&wt.branch) {
                    wt.pending_boot_prompt = None;
                    wt.pending_entry_point = None;
                    if wt.cli_session_id.is_some() {
                        wt.conversation_started = Some(true);
                    }
                }
                if let Some((_, prompt, entry_point)) =
                    self.held.iter().find(|(b, _, _)| *b == wt.branch)
                {
                    wt.pending_boot_prompt = Some(prompt.clone());
                    wt.pending_entry_point.clone_from(entry_point);
                }
            }
            Ok(())
        });
        if let Err(e) = result {
            out.warn(&format!(
                "warning: could not record the recovered workers' session ids and prompts: {e}"
            ));
        }
    }
}

/// Records each fresh relaunch's newly assigned id, replacing the old one,
/// with its conversation not yet started (`session-state`, "A fresh relaunch
/// records a new session id").
fn record_assigned_ids(session: &mut Session, relaunches: &[WorkerRelaunch]) {
    for r in relaunches {
        let Some(id) = &r.assigned_id else { continue };
        if let Some(wt) = session.worktrees.iter_mut().find(|w| w.branch == r.branch) {
            wt.cli_session_id = Some(id.clone());
            wt.conversation_started = Some(false);
        }
    }
}

/// Copies the fields a recovery owns from `from` onto the freshly re-read
/// session `s`, leaving every other field as the file has it.
fn apply_recovered_fields(s: &mut Session, from: &Session) {
    s.status = from.status.clone();
    s.mode = from.mode;
    s.dashboard_pane = from.dashboard_pane;
    s.layout = from.layout;
    s.broker_log_path.clone_from(&from.broker_log_path);
}

/// Rebuild a bare-mode (non-supervisor) session: dashboard at pane 0 (when
/// broker enabled), coding agents at pane 1+.
///
/// Returns the built session together with the layout record of what it
/// rebuilt, so [`recover_session_detached`] can re-save the session and rewrite the
/// per-repo discovery file against the layout it actually produced.
#[allow(clippy::too_many_arguments)]
fn recover_bare_session<S: std::hash::BuildHasher>(
    repo_root: &Path,
    existing: &Session,
    broker_url: Option<&str>,
    mouse: bool,
    border_affordances: bool,
    approval: ApprovalLevel,
    clis: &HashMap<String, CustomCli, S>,
    profiles: &std::collections::BTreeMap<crate::config::ProfileName, crate::config::ProfileEntry>,
    probe: ConversationProbe<'_>,
    out: &mut dyn Output,
) -> Result<(SessionPlan, SessionLayout, Vec<WorkerRelaunch>), PawError> {
    let mut warnings = LaunchWarnings::default();
    // The session's own record decides, never the current flag or config.
    let has_dashboard = existing.has_dashboard();
    let (surfaces, relaunches): (Vec<SurfaceSpec>, Vec<WorkerRelaunch>) = existing
        .worktrees
        .iter()
        .map(|entry| {
            let relaunch = cli_command_for_recovery(
                entry,
                approval,
                clis,
                profiles,
                repo_root,
                probe,
                &mut warnings,
                out,
            )?;
            Ok((
                SurfaceSpec {
                    label: entry.branch.clone(),
                    owner: entry.worktree_path.as_path().to_path_buf(),
                    launch_command: relaunch.command.clone(),
                    ..Default::default()
                },
                relaunch,
            ))
        })
        .collect::<Result<Vec<_>, PawError>>()?
        .into_iter()
        .unzip();
    let plan = SessionPlan {
        name: existing.session_name.clone(),
        mode: SessionMode::Bare,
        dashboard: has_dashboard.then(|| SurfaceSpec {
            label: "dashboard".to_string(),
            owner: repo_root.to_path_buf(),
            launch_command: dashboard_command(),
            ..Default::default()
        }),
        surfaces,
        root: repo_root.to_path_buf(),
        env: broker_url
            .map(|url| ("GIT_PAW_BROKER_URL".to_string(), url.to_string()))
            .into_iter()
            .chain(crate::terminal_env::launch_no_color_entry())
            .collect(),
        mouse,
        show_labels: border_affordances,
        grid: existing.grid_settings(),
    };

    // Reject a plan the backend cannot build BEFORE the caller re-saves the
    // session as active: a session with no surface at all. The agent cap is
    // NOT checked: recovery rebuilds what was running, with the grid the
    // session recorded, whatever the cap says now.
    if plan.dashboard.is_none() && plan.surfaces.is_empty() {
        return Err(PawError::TmuxError(
            "cannot create a session with no panes".to_owned(),
        ));
    }

    // Coding agents start at pane 1 behind a dashboard, else at pane 0.
    let layout = SessionLayout::planned(SessionMode::Bare, broker_url.is_some(), has_dashboard);
    Ok((plan, layout, relaunches))
}

/// Rebuild a supervisor-mode session with the current layout: dashboard at
/// pane 0, coding agents at panes 1..N — `N + 1` panes, whatever layout the
/// stopped session was saved with. No orchestrator pane is rebuilt, so no
/// orchestrator CLI is needed.
///
/// Returns the built session together with the layout record of what it
/// rebuilt, so [`recover_session_detached`] can re-save `dashboard_pane` and rewrite
/// the per-repo discovery file against the layout it actually produced.
fn recover_supervisor_session(
    repo_root: &Path,
    existing: &Session,
    config: &PawConfig,
    broker_url: Option<&str>,
    mouse: bool,
    probe: ConversationProbe<'_>,
    out: &mut dyn Output,
) -> Result<(SessionPlan, SessionLayout, Vec<WorkerRelaunch>), PawError> {
    let mut warnings = LaunchWarnings::default();
    // Fall back to a default config when [supervisor] is absent so a
    // re-launched session does not error on a config the prior boot
    // already accepted.
    let default_supervisor_cfg = SupervisorConfig::default();
    let supervisor_cfg = config
        .supervisor
        .as_ref()
        .unwrap_or(&default_supervisor_cfg);

    // The session's own record decides, never the current flag or config.
    let has_dashboard = existing.has_dashboard();
    let dashboard_pane = has_dashboard.then(|| SurfaceSpec {
        label: "dashboard".to_string(),
        owner: repo_root.to_path_buf(),
        launch_command: dashboard_command(),
        ..Default::default()
    });
    let (agent_panes, relaunches): (Vec<SurfaceSpec>, Vec<WorkerRelaunch>) = existing
        .worktrees
        .iter()
        .map(|entry| {
            let relaunch = cli_command_for_recovery(
                entry,
                supervisor_cfg.worker_approval(),
                &config.clis,
                &config.profiles,
                repo_root,
                probe,
                &mut warnings,
                out,
            )?;
            Ok((
                SurfaceSpec {
                    label: entry.branch.clone(),
                    owner: entry.worktree_path.as_path().to_path_buf(),
                    launch_command: relaunch.command.clone(),
                    ..Default::default()
                },
                relaunch,
            ))
        })
        .collect::<Result<Vec<_>, PawError>>()?
        .into_iter()
        .unzip();

    let env_vars: Vec<(String, String)> = broker_url
        .map(|url| ("GIT_PAW_BROKER_URL".to_string(), url.to_string()))
        .into_iter()
        .chain(crate::terminal_env::launch_no_color_entry())
        .collect();

    let plan = SessionPlan {
        name: existing.session_name.clone(),
        mode: SessionMode::Coordinated,
        dashboard: dashboard_pane,
        surfaces: agent_panes,
        root: repo_root.to_path_buf(),
        env: env_vars,
        mouse,
        show_labels: config.border_affordances_enabled(),
        grid: existing.grid_settings(),
    };

    Ok((
        plan,
        SessionLayout::planned(
            SessionMode::Coordinated,
            broker_url.is_some(),
            has_dashboard,
        ),
        relaunches,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scenario "The list survives restart and recovery and goes with the
    /// session", on the recovery side: the re-save copies only the fields a
    /// recovery owns, so the recorded invocations stay as the file has them.
    #[test]
    fn recovery_keeps_the_recorded_orchestrator_invocations() {
        let recorded = vec![crate::session::OrchestratorInvocation {
            cli: "claude".to_string(),
            cli_session_id: Some("11111111-2222-3333-4444-555555555555".to_string()),
        }];
        let mut on_disk = Session {
            orchestrator_invocations: recorded.clone(),
            ..crate::session::test_support::session()
        };
        let rebuilt = Session {
            dashboard_pane: Some(0),
            ..crate::session::test_support::session()
        };
        apply_recovered_fields(&mut on_disk, &rebuilt);
        assert_eq!(on_disk.orchestrator_invocations, recorded);
        assert_eq!(on_disk.dashboard_pane, Some(0));
    }

    fn recovery_command(
        e: &WorktreeEntry,
        level: ApprovalLevel,
        clis: &HashMap<String, CustomCli>,
    ) -> String {
        cli_command_for_recovery(
            e,
            level,
            clis,
            &std::collections::BTreeMap::new(),
            Path::new("/"),
            &|_, _| None,
            &mut LaunchWarnings::default(),
            &mut crate::commands::CaptureOutput::default(),
        )
        .unwrap()
        .command
    }
    use std::path::PathBuf;

    fn entry(cli: &str, cli_session_id: Option<&str>) -> WorktreeEntry {
        WorktreeEntry {
            branch: "feat/x".to_string(),
            worktree_path: crate::domain::WorktreePath::new(PathBuf::from("/tmp/wt-feat-x")),
            cli: cli.to_string(),
            profile: None,
            branch_created: false,
            base_branch: None,
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: None,
            cli_session_id: cli_session_id.map(String::from),
            conversation_started: None,
            spec_id: None,
            ..crate::session::test_support::worktree_entry()
        }
    }

    /// Spec scenario "Recovered Claude worker is resumed". `Manual` resolves
    /// to no flags for every CLI (built-in table), keeping this test's
    /// assertion scoped to resume-arg behaviour alone — approval-flag
    /// composition is covered separately below.
    #[test]
    fn recovered_claude_worker_command_carries_resume_args() {
        let e = entry("claude", Some("3f2c1a90-aaaa-4bbb-8ccc-1234567890ab"));
        let clis = HashMap::new();
        assert_eq!(
            recovery_command(&e, ApprovalLevel::Manual, &clis),
            "env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false claude --setting-sources project,local --resume 3f2c1a90-aaaa-4bbb-8ccc-1234567890ab"
        );
    }

    fn routine_profiles()
    -> std::collections::BTreeMap<crate::config::ProfileName, crate::config::ProfileEntry> {
        std::collections::BTreeMap::from([(
            crate::config::ProfileName::new("routine").unwrap(),
            crate::config::ProfileEntry {
                kind: crate::config::ProfileKind::Worker,
                description: "Routine".into(),
                cli: "my-agent".into(),
                args: Some("--model small".into()),
                skill: None,
                approval: None,
                timeout_seconds: None,
            },
        )])
    }

    fn recover_with_profiles(
        e: &WorktreeEntry,
        profiles: &std::collections::BTreeMap<
            crate::config::ProfileName,
            crate::config::ProfileEntry,
        >,
    ) -> (String, crate::commands::CaptureOutput) {
        let mut out = crate::commands::CaptureOutput::default();
        let command = cli_command_for_recovery(
            e,
            ApprovalLevel::Manual,
            &HashMap::new(),
            profiles,
            Path::new("/"),
            &|_, _| None,
            &mut LaunchWarnings::default(),
            &mut out,
        )
        .unwrap()
        .command;
        (command, out)
    }

    /// domain-value-objects (`code-architecture`, "A recorded session name is
    /// accepted verbatim at the deserialization edge"): a session recorded as
    /// `paw-my.app` before project-name sanitisation is rebuilt, and opened on
    /// the terminal port, under that exact name, not the `paw-my-app` that
    /// `SessionName::from_project` would build today.
    #[test]
    fn a_pre_hardening_session_is_rebuilt_under_its_recorded_name() {
        use crate::terminal::TerminalBackend;
        let recorded = crate::domain::SessionName::from_recorded("paw-my.app".to_string());
        let existing = Session {
            session_name: recorded.clone(),
            repo_path: PathBuf::from("/repo/my.app"),
            project_name: "my.app".to_string(),
            created_at: std::time::UNIX_EPOCH,
            status: crate::session::SessionStatus::Stopped,
            worktrees: vec![entry("claude", None)],
            broker_port: None,
            broker_bind: None,
            broker_log_path: None,
            mode: SessionMode::Bare,
            dashboard_pane: None,
            layout: None,
            broker_authority: None,
            grid: None,
            orchestrator_invocations: Vec::new(),
            ..crate::session::test_support::session()
        };

        let (plan, _, _) = recover_bare_session(
            Path::new("/repo/my.app"),
            &existing,
            None,
            true,
            false,
            ApprovalLevel::Manual,
            &HashMap::new(),
            &std::collections::BTreeMap::new(),
            &|_, _| None,
            &mut crate::commands::CaptureOutput::default(),
        )
        .unwrap();
        let backend = crate::terminal::fake::FakeBackend::new();
        backend.open_session(&plan).unwrap();

        assert_eq!(plan.name, "paw-my.app");
        assert!(backend.session_alive(&recorded).unwrap());
        assert!(
            !backend
                .session_alive(&crate::domain::SessionName::from_project("my.app"))
                .unwrap(),
            "the recorded name must not be re-sanitised"
        );
    }

    /// Spec scenario "A recovered worker keeps its profile's arguments".
    #[test]
    fn a_recovered_worker_keeps_its_profiles_arguments() {
        let mut e = entry("my-agent", None);
        e.profile = Some("routine".into());
        let (command, out) = recover_with_profiles(&e, &routine_profiles());
        assert!(command.contains("--model small"), "{command}");
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    /// Spec scenario "A removed profile falls back with a warning".
    #[test]
    fn a_removed_profile_falls_back_with_a_warning() {
        let mut e = entry("beta", None);
        e.profile = Some("gone".into());
        let (command, out) = recover_with_profiles(&e, &routine_profiles());
        assert_eq!(command, "beta");
        let warned: Vec<_> = out
            .warnings
            .iter()
            .filter(|w| w.contains("feat/x") && w.contains("gone"))
            .collect();
        assert_eq!(warned.len(), 1, "{:?}", out.warnings);
    }

    #[test]
    fn the_reported_resume_mode_is_the_one_the_launch_command_uses() {
        let id = "3f2c1a90-aaaa-4bbb-8ccc-1234567890ab";
        for (e, expected) in [
            (entry("claude", Some(id)), Resume::Session(id.to_string())),
            (entry("claude", None), Resume::Fresh),
            (entry("my-agent", Some(id)), Resume::Fresh),
        ] {
            let relaunch = cli_command_for_recovery(
                &e,
                ApprovalLevel::Manual,
                &HashMap::new(),
                &std::collections::BTreeMap::new(),
                Path::new("/"),
                &|_, _| None,
                &mut LaunchWarnings::default(),
                &mut crate::commands::CaptureOutput::default(),
            )
            .unwrap();
            let (command, resume) = (relaunch.command.clone(), relaunch.resume(&e));
            assert_eq!(resume, expected, "cli {}", e.cli);
            assert_eq!(
                command.contains(id),
                matches!(resume, Resume::Session(_)),
                "the command resumes exactly when the summary says so: {command}"
            );
        }
    }

    /// `session-state`, "Recovery decides from the CLI's answer, then the
    /// marker": every probe answer against every marker, for a CLI with both
    /// templates, one with only a resume template, and one with neither.
    /// Recovery re-stamps a shared broker log name onto the per-session one,
    /// and a session without a broker gets no log path.
    #[test]
    fn recovery_re_stamps_the_broker_log_path_only_with_a_broker() {
        let legacy = Session {
            broker_port: Some(9200),
            broker_log_path: Some(PathBuf::from("/old/broker.log")),
            ..crate::session::test_support::session()
        };
        assert_eq!(
            restamped_broker_log_path(&legacy).unwrap(),
            Some(session::broker_log_path(&legacy.session_name).unwrap())
        );
        let no_broker = Session {
            broker_port: None,
            broker_log_path: None,
            ..crate::session::test_support::session()
        };
        assert_eq!(restamped_broker_log_path(&no_broker).unwrap(), None);
    }

    /// session-state "Session recovery uses original broker config, not
    /// current config" and "Session recovery without original broker creates
    /// no dashboard": the saved broker wins over a changed or disabled config,
    /// and a session saved without one recovers without one.
    #[test]
    fn recovery_rebuilds_the_saved_broker_whatever_the_config_says() {
        let saved = Session {
            broker_port: Some(9200),
            broker_bind: Some("127.0.0.1".to_string()),
            ..crate::session::test_support::session()
        };
        let unsaved = Session {
            broker_port: None,
            broker_bind: None,
            ..crate::session::test_support::session()
        };
        for current in [
            config::BrokerConfig {
                enabled: true,
                port: Some(9300),
                ..Default::default()
            },
            config::BrokerConfig {
                enabled: false,
                ..Default::default()
            },
        ] {
            let rebuilt = recovery_broker_config(&saved, &current);
            assert!(rebuilt.enabled, "{current:?}");
            assert_eq!(rebuilt.port, Some(9200), "{current:?}");
            assert_eq!(rebuilt.url(), "http://127.0.0.1:9200", "{current:?}");
            assert!(
                !recovery_broker_config(&unsaved, &current).enabled,
                "{current:?}"
            );
        }
    }

    /// `session-state`, "Custom message and opt-out": a resumed worker gets
    /// the bundled message, `[workers] resume_message` in its place, or none
    /// with `resume_nudge = false`.
    #[test]
    fn the_resume_message_follows_the_config() {
        let bundled = RESUME_NUDGE.trim_end().to_string();
        for (toml, expected) in [
            ("", Some(bundled.as_str())),
            (
                "[workers]\nresume_message = \"carry on\"\n",
                Some("carry on"),
            ),
            ("[workers]\nresume_nudge = false\n", None),
        ] {
            let config = crate::config::wire::test_support::parse_config(toml).expect("config");
            let messages = RecoveryMessages::from_config(
                &config,
                Path::new("/nonexistent"),
                None,
                SessionMode::Coordinated,
            );
            assert_eq!(messages.resume.as_deref(), expected, "{toml:?}");
        }
    }

    #[test]
    fn the_resume_decision_follows_the_probe_then_the_marker() {
        use ResumeDecision::{FreshAssign, FreshNone, Resume as R};
        let resume_only = HashMap::from([(
            "my-agent".to_string(),
            CustomCli {
                command: "my-agent".to_string(),
                resume_args: Some("--continue {{SESSION_ID}}".to_string()),
                ..CustomCli::default()
            },
        )]);
        let both = CliProfile::resolve("claude", &HashMap::<String, CustomCli>::new());
        let resume_only = CliProfile::resolve("my-agent", &resume_only);
        let neither = CliProfile::resolve("my-agent", &HashMap::<String, CustomCli>::new());
        let r = || R("abc".to_string());
        let markers = [Some(true), Some(false), None];
        for (profile, probe, expected) in [
            (&both, Some(true), [r(), r(), r()]),
            (&both, Some(false), [r(), FreshAssign, FreshAssign]),
            (&both, None, [r(), FreshAssign, r()]),
            (&resume_only, Some(true), [r(), r(), r()]),
            (&resume_only, Some(false), [r(), FreshNone, FreshNone]),
            (&resume_only, None, [r(), FreshNone, r()]),
            (&neither, Some(true), [FreshNone, FreshNone, FreshNone]),
            (&neither, Some(false), [FreshNone, FreshNone, FreshNone]),
            (&neither, None, [FreshNone, FreshNone, FreshNone]),
        ] {
            for (marker, expected) in markers.into_iter().zip(expected) {
                let mut e = entry(profile.id(), Some("abc"));
                e.conversation_started = marker;
                assert_eq!(
                    resume_decision(&e, profile, probe),
                    expected,
                    "cli {} probe {probe:?} marker {marker:?}",
                    profile.id()
                );
            }
        }
        // No recorded id launches fresh without one, whatever the facts. An
        // id that is not a plain id, which would otherwise be typed into the
        // pane's shell, launches fresh too, under a new id that replaces it.
        let mut e = entry("claude", None);
        e.conversation_started = Some(true);
        assert_eq!(resume_decision(&e, &both, Some(true)), FreshNone);
        for id in ["x; touch /tmp/pwned", "a b", "$(id)", ""] {
            let mut e = entry("claude", Some(id));
            e.conversation_started = Some(true);
            assert_eq!(
                resume_decision(&e, &both, Some(true)),
                FreshAssign,
                "{id:?}"
            );
            assert_eq!(
                resume_decision(&e, &resume_only, Some(true)),
                FreshNone,
                "{id:?}"
            );
        }
    }

    /// `session-state`, "Transcript absent relaunches fresh" and "New id
    /// replaces the old one": the pane command carries a new id after
    /// `--session-id`, never `--resume` with the old one, and the plan
    /// carries that id to record.
    #[test]
    fn an_absent_conversation_relaunches_fresh_under_a_new_id() {
        let e = entry("claude", Some("abc"));
        let relaunch = cli_command_for_recovery(
            &e,
            ApprovalLevel::Manual,
            &HashMap::new(),
            &std::collections::BTreeMap::new(),
            Path::new("/"),
            &|_, _| Some(false),
            &mut LaunchWarnings::default(),
            &mut crate::commands::CaptureOutput::default(),
        )
        .unwrap();
        let new_id = relaunch.assigned_id.clone().expect("a new id is assigned");
        assert_ne!(new_id, "abc");
        assert!(
            relaunch.command.contains(&format!("--session-id {new_id}")),
            "{}",
            relaunch.command
        );
        assert!(
            !relaunch.command.contains("--resume"),
            "{}",
            relaunch.command
        );
        assert_eq!(relaunch.resume(&e), Resume::Fresh);

        let mut session = Session {
            session_name: crate::domain::SessionName::from_recorded("paw-x".to_string()),
            repo_path: PathBuf::from("/repo"),
            project_name: "x".to_string(),
            created_at: std::time::UNIX_EPOCH,
            status: SessionStatus::Stopped,
            worktrees: vec![e],
            broker_port: None,
            broker_bind: None,
            broker_log_path: None,
            mode: SessionMode::Bare,
            dashboard_pane: None,
            layout: None,
            broker_authority: None,
            grid: None,
            orchestrator_invocations: Vec::new(),
            ..crate::session::test_support::session()
        };
        record_assigned_ids(&mut session, &[relaunch]);
        assert_eq!(
            session.worktrees[0].cli_session_id.as_deref(),
            Some(new_id.as_str())
        );
        assert_eq!(session.worktrees[0].conversation_started, Some(false));
    }

    /// `session-state`, "Fresh worker gets its launch prompt": with a broker,
    /// a rebuilt launch prompt is the same composition a launch builds — boot
    /// block, task prose, worktree rule — and is submitted; a held prompt wins
    /// over it; and in a bare session a worker with no spec gets what a plain
    /// start pre-fills, left for the human to finish.
    #[test]
    fn a_fresh_worker_gets_the_launch_prompt_a_launch_would_build() {
        let profile = CliProfile::resolve("claude", &HashMap::<String, CustomCli>::new());
        let url = "http://127.0.0.1:9120";
        let messages = |bare| RecoveryMessages {
            resume: None,
            broker_url: Some(url.to_string()),
            specs: Vec::new(),
            clis: HashMap::new(),
            bare,
            mode_budget: std::time::Duration::ZERO,
        };
        let boot = crate::skills::build_boot_block("feat/x", url, &profile, false);
        let root = Path::new("/tmp/wt-feat-x");
        let prose = super::super::launch::build_task_prompt(None).prose;
        let with_task =
            super::super::launch::compose_launch_prompt(Some(&boot), Some(&prose), root);
        let prefilled = super::super::launch::compose_launch_prompt(Some(&boot), None, root);

        let untasked = entry("claude", Some("abc"));
        let mut tasked = untasked.clone();
        tasked.spec_id = Some("gone".to_string());
        let mut held = untasked.clone();
        held.pending_boot_prompt = Some("HELD".to_string());
        held.pending_entry_point = Some("/go".to_string());

        let prompt = |text: &str, entry_point: Option<&str>, prefill| LaunchPrompt {
            text: text.to_string(),
            entry_point: entry_point.map(String::from),
            prefill,
        };
        for (bare, e, expected, case) in [
            (
                false,
                &untasked,
                prompt(&with_task, None, false),
                "coordinated",
            ),
            (true, &tasked, prompt(&with_task, None, false), "bare, spec"),
            (
                true,
                &untasked,
                prompt(&prefilled, None, true),
                "bare, no spec",
            ),
            (true, &held, prompt("HELD", Some("/go"), false), "held"),
            (false, &held, prompt("HELD", Some("/go"), false), "held"),
        ] {
            assert_eq!(
                messages(bare).launch_prompt(e, &profile, false),
                expected,
                "{case}"
            );
        }
    }

    /// A session `paw-x` with one `claude` worker on `feat/x` in `worktree`,
    /// saved in a store under `store_dir`, and a fake terminal whose surface 1
    /// is that worktree's pane showing `screens` in turn.
    fn fake_recovered(
        worktree: &Path,
        store_dir: &Path,
        id: Option<&str>,
        screens: &[Option<&str>],
        process: &str,
    ) -> (
        crate::terminal::fake::FakeBackend,
        SessionStore,
        Session,
        crate::terminal::SurfaceId,
    ) {
        let mut e = entry("claude", id);
        e.worktree_path = crate::domain::WorktreePath::new(worktree.to_path_buf());
        e.conversation_started = id.map(|_| true);
        let session = Session {
            session_name: crate::domain::SessionName::from_recorded("paw-x".to_string()),
            repo_path: PathBuf::from("/repo"),
            project_name: "x".to_string(),
            created_at: std::time::UNIX_EPOCH,
            status: SessionStatus::Active,
            worktrees: vec![e],
            broker_port: None,
            broker_bind: None,
            broker_log_path: None,
            mode: SessionMode::Coordinated,
            dashboard_pane: Some(0),
            layout: None,
            broker_authority: None,
            grid: None,
            orchestrator_invocations: Vec::new(),
            ..crate::session::test_support::session()
        };
        let store = SessionStore::in_dir(store_dir);
        store.create(&session, |_| {}).expect("save session");
        let backend = crate::terminal::fake::FakeBackend::new();
        let surface = backend.add_surface("paw-x", 1, Some(worktree));
        backend.script_screens(&surface, screens);
        backend.script_foreground_process(&surface, Some(process));
        (backend, store, session, surface)
    }

    fn typed(backend: &crate::terminal::fake::FakeBackend) -> Vec<String> {
        backend
            .operations()
            .into_iter()
            .filter_map(|op| match op {
                crate::terminal::fake::Operation::SendText { text, .. }
                | crate::terminal::fake::Operation::PrefillText { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    fn relaunched(backend: &crate::terminal::fake::FakeBackend) -> Vec<String> {
        backend
            .operations()
            .into_iter()
            .filter_map(|op| match op {
                crate::terminal::fake::Operation::RelaunchSurface { command, .. } => Some(command),
                _ => None,
            })
            .collect()
    }

    /// `supervisor-unattended-operation`, "Exited worker is relaunched": a
    /// worker whose CLI exited while the host slept is relaunched with its
    /// resume arguments and, once ready, receives the resume message.
    #[test]
    fn an_exited_worker_is_relaunched_with_its_resume_arguments_and_nudged() {
        let worktree = tempfile::tempdir().unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        let (backend, store, session, _) = fake_recovered(
            worktree.path(),
            store_dir.path(),
            Some("abc"),
            &[Some("user@host repo $"), Some("? for shortcuts")],
            "zsh",
        );

        relaunch_worker_in(
            &backend,
            Path::new("/"),
            &PawConfig::default(),
            &store,
            &session,
            &|_, _| None,
            "feat-x",
            1,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("relaunched");

        let commands = relaunched(&backend);
        assert_eq!(commands.len(), 1, "{commands:?}");
        assert!(commands[0].contains("--resume abc"), "{commands:?}");
        let texts = typed(&backend);
        assert_eq!(texts.len(), 1, "{texts:?}");
        assert!(
            texts[0].starts_with("git-paw restarted this session"),
            "{texts:?}"
        );
    }

    /// A pane whose CLI is alive is never relaunched into, whatever its
    /// footer ends in: Claude's auto, accept-edits and bypass footers, a
    /// context gauge ending in `%`, or a screen that looks like a shell while
    /// the pane runs the CLI.
    #[test]
    fn a_live_cli_pane_is_not_relaunched_into() {
        for (screen, process) in [
            ("? for shortcuts\nopus · ctx 45%", "zsh"),
            (
                "> \n⏵⏵ auto mode on (shift+tab to cycle) · Context left until auto-compact: 8%",
                "claude",
            ),
            (
                "> \n⏵⏵ accept edits on (shift+tab to cycle) · ctx 45%",
                "claude",
            ),
            (
                "> \n⏵⏵ bypass permissions on (shift+tab to cycle) · 12%",
                "claude",
            ),
            ("user@host repo $", "claude"),
        ] {
            let worktree = tempfile::tempdir().unwrap();
            let store_dir = tempfile::tempdir().unwrap();
            let (backend, store, session, _) = fake_recovered(
                worktree.path(),
                store_dir.path(),
                Some("abc"),
                &[Some(screen)],
                process,
            );

            let result = relaunch_worker_in(
                &backend,
                Path::new("/"),
                &PawConfig::default(),
                &store,
                &session,
                &|_, _| None,
                "feat-x",
                1,
                &mut crate::commands::CaptureOutput::default(),
            );

            assert!(result.is_err(), "{screen:?} / {process}");
            assert!(relaunched(&backend).is_empty(), "{screen:?} / {process}");
            assert!(typed(&backend).is_empty(), "{screen:?} / {process}");
        }
    }

    /// `session-state`, "A task-less bare worker is pre-filled, not started":
    /// the prompt is left in the composer, nothing is submitted, and the
    /// session file records no started conversation.
    #[test]
    fn a_task_less_bare_worker_is_prefilled_not_submitted() {
        let worktree = tempfile::tempdir().unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        let (backend, store, session, _) = fake_recovered(
            worktree.path(),
            store_dir.path(),
            None,
            &[Some("? for shortcuts")],
            "claude",
        );
        let relaunch = cli_command_for_recovery(
            &session.worktrees[0],
            ApprovalLevel::Manual,
            &HashMap::new(),
            &std::collections::BTreeMap::new(),
            Path::new("/"),
            &|_, _| None,
            &mut LaunchWarnings::default(),
            &mut crate::commands::CaptureOutput::default(),
        )
        .unwrap();
        let messages = RecoveryMessages {
            resume: Some("carry on".to_string()),
            broker_url: None,
            specs: Vec::new(),
            clis: HashMap::new(),
            bare: true,
            mode_budget: std::time::Duration::ZERO,
        };

        deliver_recovery_messages(
            &backend,
            &store,
            &session.session_name,
            &session.worktrees,
            &[relaunch],
            &messages,
            &mut crate::commands::CaptureOutput::default(),
        );

        let ops = backend.operations();
        let prefilled: Vec<&String> = ops
            .iter()
            .filter_map(|op| match op {
                crate::terminal::fake::Operation::PrefillText { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(prefilled.len(), 1, "{ops:?}");
        assert!(
            prefilled[0].contains("Your worktree root is"),
            "{prefilled:?}"
        );
        assert!(
            !ops.iter().any(|op| matches!(
                op,
                crate::terminal::fake::Operation::SendText { .. }
                    | crate::terminal::fake::Operation::SendKey { .. }
            )),
            "nothing is submitted: {ops:?}"
        );
        let saved = crate::session::load_session_from(&session.session_name, store_dir.path())
            .unwrap()
            .unwrap();
        assert_eq!(
            saved.worktrees[0], session.worktrees[0],
            "the entry is unchanged"
        );
    }

    /// `session-state`, "A blocked pane is warned about, not typed into": a
    /// fresh worker whose CLI keeps exiting leaves a bare shell after the
    /// gate gives up, so its launch prompt is not typed (each line would run
    /// as a shell command); it is warned about and held.
    #[test]
    fn a_pane_left_at_a_shell_gets_no_prompt_and_keeps_it_held() {
        let worktree = tempfile::tempdir().unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        let (backend, store, session, _) = fake_recovered(
            worktree.path(),
            store_dir.path(),
            None,
            &[Some("user@host repo $")],
            "zsh",
        );
        let relaunch = cli_command_for_recovery(
            &session.worktrees[0],
            ApprovalLevel::Manual,
            &HashMap::new(),
            &std::collections::BTreeMap::new(),
            Path::new("/"),
            &|_, _| None,
            &mut LaunchWarnings::default(),
            &mut crate::commands::CaptureOutput::default(),
        )
        .unwrap();
        let messages = RecoveryMessages {
            resume: Some("carry on".to_string()),
            broker_url: None,
            specs: Vec::new(),
            clis: HashMap::new(),
            bare: false,
            mode_budget: std::time::Duration::ZERO,
        };
        let mut out = crate::commands::CaptureOutput::default();

        deliver_recovery_messages(
            &backend,
            &store,
            &session.session_name,
            &session.worktrees,
            &[relaunch],
            &messages,
            &mut out,
        );

        assert!(typed(&backend).is_empty(), "{:?}", typed(&backend));
        assert!(
            out.warnings
                .iter()
                .any(|w| w.contains("feat/x") && w.contains("bare shell")),
            "{:?}",
            out.warnings
        );
        let saved = crate::session::load_session_from(&session.session_name, store_dir.path())
            .unwrap()
            .unwrap();
        assert!(
            saved.worktrees[0]
                .pending_boot_prompt
                .as_deref()
                .is_some_and(|p| p.contains("Your worktree root is")),
            "{:?}",
            saved.worktrees[0].pending_boot_prompt
        );
    }

    /// `supervisor-launch`, "A worker launched at auto must start in auto
    /// mode", through the recovery a re-run `git paw start` takes for a
    /// stopped session: a worker relaunched at `auto` that came up in manual
    /// mode is sent nothing, keeps its launch prompt held, and the delivery
    /// reports the error the start fails with.
    #[test]
    fn a_recovered_worker_in_manual_mode_gets_nothing_and_fails_the_start() {
        let worktree = tempfile::tempdir().unwrap();
        let store_dir = tempfile::tempdir().unwrap();
        let (backend, store, session, _) = fake_recovered(
            worktree.path(),
            store_dir.path(),
            None,
            &[Some(
                "? for shortcuts\n  ⏸ manual mode on (shift+tab to cycle)",
            )],
            "claude",
        );
        let relaunch = cli_command_for_recovery(
            &session.worktrees[0],
            ApprovalLevel::Auto,
            &HashMap::new(),
            &std::collections::BTreeMap::new(),
            Path::new("/"),
            &|_, _| None,
            &mut LaunchWarnings::default(),
            &mut crate::commands::CaptureOutput::default(),
        )
        .unwrap();
        let messages = RecoveryMessages {
            resume: Some("carry on".to_string()),
            broker_url: None,
            specs: Vec::new(),
            clis: HashMap::new(),
            bare: false,
            mode_budget: std::time::Duration::ZERO,
        };

        let delivered = deliver_recovery_messages(
            &backend,
            &store,
            &session.session_name,
            &session.worktrees,
            &[relaunch],
            &messages,
            &mut crate::commands::CaptureOutput::default(),
        );

        assert!(typed(&backend).is_empty(), "{:?}", typed(&backend));
        let err = delivered.wrong_mode.expect("the start fails");
        assert!(
            err.to_string().contains("'feat/x' started in manual mode"),
            "{err}"
        );
        let saved = crate::session::load_session_from(&session.session_name, store_dir.path())
            .unwrap()
            .unwrap();
        assert!(
            saved.worktrees[0]
                .pending_boot_prompt
                .as_deref()
                .is_some_and(|p| p.contains("Your worktree root is")),
            "{:?}",
            saved.worktrees[0].pending_boot_prompt
        );
    }

    /// A resumed pane carries the fresh command the readiness gate relaunches
    /// when the resume exits, under an id of its own.
    #[test]
    fn a_resumed_worker_carries_a_fresh_fallback() {
        let relaunch = cli_command_for_recovery(
            &entry("claude", Some("abc")),
            ApprovalLevel::Manual,
            &HashMap::new(),
            &std::collections::BTreeMap::new(),
            Path::new("/"),
            &|_, _| Some(true),
            &mut LaunchWarnings::default(),
            &mut crate::commands::CaptureOutput::default(),
        )
        .unwrap();
        assert!(relaunch.command.contains("--resume abc"));
        let (fallback, id) = relaunch.fallback.expect("a resumed pane has a fallback");
        let id = id.expect("claude assigns an id");
        assert_ne!(id, "abc");
        assert!(
            fallback.contains(&format!("--session-id {id}")),
            "{fallback}"
        );
    }

    /// Spec scenario "Entry without an id launches fresh".
    #[test]
    fn entry_without_an_id_launches_fresh() {
        let e = entry("claude", None);
        let clis = HashMap::new();
        assert_eq!(
            recovery_command(&e, ApprovalLevel::Manual, &clis),
            "env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false claude --setting-sources project,local"
        );
    }

    /// Spec scenario "CLI without a resume template launches fresh".
    #[test]
    fn cli_without_a_resume_template_launches_fresh() {
        let e = entry("my-agent", Some("3f2c1a90-aaaa-4bbb-8ccc-1234567890ab"));
        let clis = HashMap::new();
        assert_eq!(
            recovery_command(&e, ApprovalLevel::Manual, &clis),
            "my-agent"
        );
    }

    /// `supervisor-config`'s ADDED requirement ("resolved approval flags
    /// apply on every worker-launch path") covers recovery too: a CLI whose
    /// resolved flags for `approval` are non-empty carries them in the
    /// recovered pane's command.
    #[test]
    fn recovered_worker_command_carries_resolved_approval_flags() {
        let e = entry("claude", None);
        let clis = HashMap::new();
        assert_eq!(
            recovery_command(&e, ApprovalLevel::Auto, &clis),
            "env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false claude --setting-sources project,local --permission-mode auto"
        );
    }

    /// A per-CLI `approval_args` override reaches recovery, and combines
    /// with resume args in the same order `attach_agent` uses: CLI, approval
    /// flags, then session-id/resume args.
    #[test]
    fn recovered_worker_combines_override_approval_flags_with_resume_args() {
        let e = entry("my-agent", Some("3f2c1a90-aaaa-4bbb-8ccc-1234567890ab"));
        let mut clis = HashMap::new();
        clis.insert(
            "my-agent".to_string(),
            CustomCli {
                command: "my-agent".to_string(),
                display_name: None,
                submit_delay_ms: None,
                settings_path: None,
                approval_args: HashMap::from([("full-auto".to_string(), "--my-flag".to_string())]),
                prompt_profile: None,
                session_id_args: None,
                resume_args: Some("--continue {{SESSION_ID}}".to_string()),
                mcp: None,
                headless_args: None,
                family: None,
                args: None,
                sandbox: None,
                sandbox_args: None,
                inherit_operator_config: false,
            },
        );
        assert_eq!(
            recovery_command(&e, ApprovalLevel::FullAuto, &clis),
            "my-agent --my-flag --continue 3f2c1a90-aaaa-4bbb-8ccc-1234567890ab"
        );
    }

    /// Spec scenario "Recovery builds the full command" (`cli-provider`).
    #[test]
    fn recovery_carries_approval_flags_then_resume_args() {
        let e = entry("claude", Some("abc-123"));
        assert_eq!(
            recovery_command(&e, ApprovalLevel::Auto, &HashMap::new()),
            "env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false claude --setting-sources project,local --permission-mode auto --resume abc-123"
        );
    }

    /// A recovered worker keeps its entry's `args`, before the approval
    /// flags, so a per-profile model survives recovery.
    #[test]
    fn recovery_carries_the_entry_args() {
        let e = entry("claude", Some("abc-123"));
        let clis = HashMap::from([(
            "claude".to_string(),
            CustomCli {
                command: "claude".to_string(),
                args: Some("--model sonnet".to_string()),
                ..CustomCli::default()
            },
        )]);
        assert_eq!(
            recovery_command(&e, ApprovalLevel::Auto, &clis),
            "env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false claude --model sonnet --setting-sources project,local --permission-mode auto --resume abc-123"
        );
    }

    /// Empty resolved flags yield the bare CLI name with no trailing
    /// separator (`supervisor-config`'s "Empty resolved flags launch the
    /// bare command" scenario).
    #[test]
    fn recovered_worker_with_empty_flags_has_no_trailing_separator() {
        let e = entry("unmapped-cli", None);
        let clis = HashMap::new();
        assert_eq!(
            recovery_command(&e, ApprovalLevel::Auto, &clis),
            "unmapped-cli"
        );
    }

    /// `code-architecture` scenario "Launch plan is asserted without tmux": a
    /// two-worktree plan with the broker enabled, opened through the fake
    /// backend, records one dashboard surface and two coding surfaces with
    /// their labels, owners and launch commands, then evens the agent grid.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn launch_plan_is_asserted_without_tmux() {
        use crate::terminal::fake::{FakeBackend, Operation};
        use crate::terminal::{GridGeometry, TerminalBackend};

        let mut a = entry("claude", None);
        a.branch = "feat/a".to_string();
        a.worktree_path =
            crate::domain::WorktreePath::new(PathBuf::from("/repo/.git-paw/worktrees/feat-a"));
        let mut b = entry("codex", None);
        b.branch = "feat/b".to_string();
        b.worktree_path =
            crate::domain::WorktreePath::new(PathBuf::from("/repo/.git-paw/worktrees/feat-b"));
        let existing = Session {
            session_name: crate::domain::SessionName::from_recorded("paw-proj".to_string()),
            repo_path: PathBuf::from("/repo"),
            project_name: "proj".to_string(),
            created_at: std::time::SystemTime::now(),
            status: SessionStatus::Stopped,
            worktrees: vec![a, b],
            broker_port: Some(9119),
            broker_bind: Some("127.0.0.1".to_string()),
            broker_log_path: None,
            mode: SessionMode::Bare,
            dashboard_pane: Some(0),
            layout: None,
            broker_authority: None,
            grid: None,
            orchestrator_invocations: Vec::new(),
            ..crate::session::test_support::session()
        };
        let clis = HashMap::new();
        let (plan, layout, _) = recover_bare_session(
            Path::new("/repo"),
            &existing,
            Some("http://127.0.0.1:9119"),
            true,
            true,
            ApprovalLevel::Manual,
            &clis,
            &std::collections::BTreeMap::new(),
            &|_, _| None,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("a two-agent plan builds");

        let fake = FakeBackend::new();
        launch_session(
            &fake,
            &plan,
            &layout,
            None,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("the fake opens it");

        let ops = fake.operations();
        let Operation::OpenSession(opened) = &ops[0] else {
            panic!("the launch opens the session first, got {ops:?}");
        };
        let dashboard = opened.dashboard.as_ref().expect("broker → dashboard");
        assert_eq!(dashboard.label, "dashboard");
        assert_eq!(dashboard.owner, PathBuf::from("/repo"));
        assert!(dashboard.launch_command.ends_with("__dashboard"));
        let coding: Vec<(&str, &Path, &str)> = opened
            .surfaces
            .iter()
            .map(|s| {
                (
                    s.label.as_str(),
                    s.owner.as_path(),
                    s.launch_command.as_str(),
                )
            })
            .collect();
        assert_eq!(
            coding,
            vec![
                (
                    "feat/a",
                    Path::new("/repo/.git-paw/worktrees/feat-a"),
                    "env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false claude --setting-sources project,local"
                ),
                (
                    "feat/b",
                    Path::new("/repo/.git-paw/worktrees/feat-b"),
                    "codex"
                ),
            ]
        );
        // Three surfaces now exist, owned as planned, in layout order.
        let owners: Vec<_> = fake
            .list_surfaces(&crate::domain::SessionName::from_recorded(
                "paw-proj".to_string(),
            ))
            .unwrap()
            .into_iter()
            .map(|s| (s.position, s.owner))
            .collect();
        assert_eq!(
            owners,
            vec![
                (0, Some(PathBuf::from("/repo"))),
                (1, Some(PathBuf::from("/repo/.git-paw/worktrees/feat-a"))),
                (2, Some(PathBuf::from("/repo/.git-paw/worktrees/feat-b"))),
            ]
        );
        assert_eq!(
            ops[1],
            Operation::Layout {
                session: "paw-proj".to_string(),
                grid: GridGeometry {
                    first_agent: 1,
                    agent_count: 2,
                    has_top_row: true,
                    agents_per_row: crate::surface::DEFAULT_AGENTS_PER_ROW,
                    ..Default::default()
                },
            }
        );
        // The fake spawns no process: nothing here touched a terminal.
        assert!(ops.iter().all(|op| !op.is_keystroke()));
    }
}
