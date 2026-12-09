//! `git paw add <branch>` — hot-attach a worktree + agent pane to a running
//! grid session (bare or supervised), through the same attach primitives
//! ([`super::launch`]) a start-time agent uses.

use crate::agent_cli::CliProfile;
use crate::broker;
use crate::config::SupervisorConfig;
use crate::detect;
use crate::domain::BranchName;
use crate::error::PawError;
use crate::git;
use crate::output::{self, AddOutput};
use crate::session::store::SessionStore;
use crate::session::{self, SessionStatus};
use crate::surface::SessionLayout;
use crate::terminal::tmux::TmuxBackend;
use crate::terminal::{GridGeometry, SurfacePlacement, TerminalBackend};
use crate::tmux;

use super::entry_points::{PendingEntryPoint, submit_entry_points};
use super::helpers::{
    agent_pane_offset, config_to_custom_defs, legacy_tiled_layout_unsupported,
    session_has_live_agents,
};
use super::launch::{
    AddedAgentBroker, AttachContext, AttachedAgent, AutoModeCheck, LaunchWarnings, attach_agent,
    dry_run_launch_command, gate_pane_or_fail_on_dialog, remove_added_agent, runs_line,
    submit_prompt_to_pane, worker_label, write_repo_discovery_file,
};
use super::{CommandContext, Output};

/// Options for [`add`]: the `git paw add` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddOptions {
    /// The branch to attach (required unless `from_spec` is given).
    pub branch: Option<String>,
    /// `--cli`.
    pub cli: Option<String>,
    /// `--profile`: the new pane's worker profile.
    pub profile: Option<String>,
    /// `--from-spec`: attach the branch of this spec.
    pub from_spec: Option<String>,
    /// `--no-rebase`: do not rebase an existing branch onto the default branch.
    pub no_rebase: bool,
    /// `--json`: print the result as a JSON document instead of the
    /// confirmation line.
    pub json: bool,
    /// `--dry-run`: print the plan and change nothing.
    pub dry_run: bool,
}

/// What [`add`] attached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddOutcome {
    /// The session the agent joined.
    pub session_name: String,
    /// The branch attached.
    pub branch: String,
    /// The new agent's pane index.
    pub pane_index: usize,
    /// The CLI launched for it.
    pub cli: String,
    /// Its worktree directory.
    pub worktree_path: std::path::PathBuf,
    /// Whether the session is paused (the agent starts on `git paw start`).
    pub paused: bool,
    /// Whether this was a `--dry-run` preview that attached nothing.
    pub dry_run: bool,
    /// The new pane's launch command (for a dry run, the one it would run).
    pub launch_command: String,
}

/// `git paw add <branch>` — hot-attach a worktree + agent pane to a running
/// session (capability `add-branch`).
///
/// With `--json` the progress lines go to stderr, the confirmation line is
/// suppressed, and the result is printed as an [`AddOutput`] document.
///
/// With `--dry-run` the add is resolved and refused exactly as a real one,
/// then its plan is printed and nothing is changed.
///
/// # Errors
///
/// Returns an error when the repository has no running session, the branch
/// is already an agent, no CLI can be resolved, or a launch step fails.
// By value: the command library's `add` takes its options like every command.
#[allow(clippy::needless_pass_by_value)]
pub fn add(
    ctx: &CommandContext,
    opts: AddOptions,
    out: &mut dyn Output,
) -> Result<AddOutcome, PawError> {
    // A `--profile` that names no worker profile (or a delegate one) is
    // refused before anything else is looked at.
    if let Some(name) = opts.profile.as_deref() {
        crate::worker::profile_flag_choice(ctx.config(out)?, name)?;
    }
    let json = opts.json;
    let outcome = if opts.dry_run {
        preview_add(ctx, &opts, out)?
    } else if json {
        attach_new_agent(ctx, &opts, &mut output::ProgressToStderr(out))?
    } else {
        return attach_new_agent(ctx, &opts, out);
    };
    if json {
        let doc = AddOutput {
            schema_version: output::SCHEMA_VERSION,
            session: outcome.session_name.clone(),
            branch: outcome.branch.clone(),
            agent_id: BranchName::new(&outcome.branch).agent_id().into_string(),
            cli: outcome.cli.clone(),
            worktree_path: outcome
                .worktree_path
                .as_path()
                .to_string_lossy()
                .into_owned(),
            paused: outcome.paused,
            dry_run: outcome.dry_run,
            launch_command: outcome.launch_command.clone(),
        };
        output::print_json(out, &doc, true)?;
    }
    Ok(outcome)
}

/// An add resolved up to its first mutation: everything a real add checks
/// before it touches the world, shared by the real add and its dry run.
struct AddPlan {
    session: session::Session,
    paused: bool,
    session_layout: SessionLayout,
    config: crate::config::PawConfig,
    branch: String,
    spec_entry: Option<crate::specs::SpecEntry>,
    worker: crate::worker::WorkerLaunch,
}

/// What `add --dry-run` prints: the resolved worker, where its worktree would
/// go and the command its pane would run.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AddPreview {
    session_name: String,
    paused: bool,
    branch: String,
    worker_label: String,
    worktree_display: String,
    launch_command: String,
}

/// The `add --dry-run` plan, in `start --dry-run`'s shape.
fn render_add_plan(preview: &AddPreview) -> Vec<String> {
    let mut lines = vec![
        "Dry run — add plan:".to_string(),
        String::new(),
        format!("  Session:  {}", preview.session_name),
    ];
    if preview.paused {
        lines.push("  Status:   paused — the agent starts on the next `git paw start`".to_string());
    }
    lines.push(String::new());
    lines.push(format!(
        "  {} \u{2192} {} ({})",
        preview.branch, preview.worker_label, preview.worktree_display
    ));
    lines.push(runs_line(&preview.launch_command));
    lines
}

/// `add --dry-run`: resolve without the add/remove lock, print the plan and
/// change nothing.
fn preview_add(
    ctx: &CommandContext,
    opts: &AddOptions,
    out: &mut dyn Output,
) -> Result<AddOutcome, PawError> {
    let repo_root = ctx.repo_root();
    let plan = resolve_add(ctx, opts, out)?;
    let placement = plan.config.worktree_placement();
    let launch_command = dry_run_launch_command(
        &plan.worker,
        &plan.config.clis,
        repo_root,
        &mut LaunchWarnings::default(),
        out,
    )?;
    let preview = AddPreview {
        session_name: plan.session.session_name.to_string(),
        paused: plan.paused,
        branch: plan.branch.clone(),
        worker_label: worker_label(&plan.worker),
        worktree_display: git::worktree_display_path(repo_root, &plan.branch, placement)?,
        launch_command,
    };
    if !opts.json {
        for line in render_add_plan(&preview) {
            out.line(&line);
        }
    }
    Ok(AddOutcome {
        pane_index: agent_pane_offset(&plan.session) + plan.session.worktrees.len(),
        worktree_path: git::worktree_path_for(repo_root, &plan.branch, placement)?,
        cli: plan.worker.cli,
        session_name: preview.session_name,
        branch: preview.branch,
        paused: preview.paused,
        dry_run: true,
        launch_command: preview.launch_command,
    })
}

/// Resolve the add: the session and its effective status, the branch or
/// spec, the worker and its CLI, the agent-id clash and the agent cap —
/// refusing wherever a real add refuses, and changing nothing.
#[allow(clippy::too_many_lines)]
fn resolve_add(
    ctx: &CommandContext,
    opts: &AddOptions,
    out: &mut dyn Output,
) -> Result<AddPlan, PawError> {
    let branch_arg = opts.branch.as_deref();
    let cli_flag = opts.cli.as_deref();
    let profile_flag = opts.profile.as_deref();
    let from_spec = opts.from_spec.as_deref();
    let repo_root = ctx.repo_root();

    // 4.1 Resolve the active session; error cleanly when none.
    let Some(existing) = session::find_session_for_repo(repo_root)? else {
        return Err(PawError::SessionError(
            "no active session for this repository. Start one with `git paw start`.".to_string(),
        ));
    };

    let effective = existing.effective_status(|n| session_has_live_agents(n, &existing));
    let paused = match effective {
        SessionStatus::Active => false,
        SessionStatus::Paused => true,
        SessionStatus::Stopped => {
            return Err(PawError::SessionError(format!(
                "session '{}' is stopped — recover it with `git paw start` before adding agents.",
                existing.session_name
            )));
        }
    };

    // Every reserved-index and geometry fact about the live window — the
    // first coding-agent pane, whether the grid sits under a dashboard top
    // row — comes from this one record, never from `SessionMode`.
    let session_layout = SessionLayout::of(&existing);

    // Hot-attach works on every grid session — bare, spec-driven and
    // supervised alike, including a supervised one an earlier binary saved
    // (its recorded offset still resolves). Only a live session built with the
    // earlier tiled layout is refused, and it is refused HERE: before the
    // worktree, the pane or the session JSON is touched.
    if session_layout.is_legacy_tiled() {
        return Err(legacy_tiled_layout_unsupported(
            &existing.session_name,
            "add",
        ));
    }
    // The new pane splits off the grid's last pane, so a live session whose
    // grid window is gone (only its broker window left) has nothing to split.
    let backend = TmuxBackend::new();
    if backend
        .session_alive(&existing.session_name)
        .unwrap_or(false)
        && backend.list_surfaces(&existing.session_name)?.is_empty()
    {
        return Err(PawError::SessionError(format!(
            "session '{}' has no agent grid to add to. Run `git paw stop`, then \
             `git paw start` to relaunch it.",
            existing.session_name
        )));
    }

    tmux::ensure_tmux_installed()?;
    let config = ctx.config(out)?.clone();

    // 4.2 Resolve the branch (and spec) from the positional arg or
    // --from-spec.
    let (branch, spec_entry): (String, Option<crate::specs::SpecEntry>) =
        if let Some(spec_name) = from_spec {
            let discovered = crate::specs::scan_specs(&config, repo_root)?;
            // resolve_specs errors with the discovered candidate list on an
            // unknown name — exactly the UX `--specs NAME` gives.
            let mut resolved =
                crate::specs::resolve::resolve_specs(&discovered, &[spec_name.to_string()])?;
            let spec = resolved.drain(..).next().ok_or_else(|| {
                PawError::SpecError(format!("spec '{spec_name}' resolved to no entries"))
            })?;
            (spec.branch.clone(), Some(spec))
        } else {
            // clap's `required_unless_present = "from_spec"` rejects this first;
            // the error is defence in depth should that attribute ever drift.
            let branch = branch_arg
                .ok_or_else(|| {
                    PawError::BranchError("a branch is required unless --from-spec is given".into())
                })?
                .to_string();
            (branch, None)
        };

    if existing.worktrees.iter().any(|w| w.branch == branch) {
        return Err(PawError::SessionError(format!(
            "branch '{branch}' is already an agent in session '{}'.",
            existing.session_name
        )));
    }
    git::refuse_main_checkout_branch(repo_root, &branch)?;

    // Effective worker: --profile / --cli > spec paw_profile / paw_cli >
    // the session's first worker (its recorded profile, else its CLI) >
    // default_profile > default_cli.
    let session_first = existing
        .worktrees
        .first()
        .map(|w| (w.cli.as_str(), w.profile.as_deref()));
    let choice = crate::worker::resolve_add_worker(
        &config,
        profile_flag,
        cli_flag,
        spec_entry.as_ref(),
        session_first,
    )?
    .ok_or_else(|| {
        PawError::ConfigError(
            "no CLI specified and the session has no default to fall back to; pass --cli <id>."
                .to_string(),
        )
    })?;
    let default_sup = SupervisorConfig::default();
    let supervisor_cfg = config.supervisor.as_ref().unwrap_or(&default_sup);
    let worker =
        crate::worker::WorkerLaunch::resolve(&choice, &config, supervisor_cfg.worker_approval())?;
    let agent_cli = worker.cli.as_str();

    // 4.3 Validate the CLI against detected CLIs — before mutating anything.
    // A CLI already in use by a session agent is trusted (it was accepted at
    // start, and may be a custom CLI absent from this machine's detect set),
    // so only a CLI that is neither detected nor already running is rejected.
    // This is what catches an unknown `--cli nonesuch` without breaking the
    // common "fall back to the session's CLI" path.
    let custom_defs = config_to_custom_defs(&config);
    let detected = detect::detect_clis(&custom_defs);
    let agent_profile = CliProfile::resolve(agent_cli, &config.clis);
    let agent_cli_base = agent_profile.id();
    let cli_in_session = existing
        .worktrees
        .iter()
        .any(|w| CliProfile::resolve(&w.cli, &config.clis).id() == agent_cli_base);
    // A worker profile's CLI is checked by the launch itself, with an error
    // naming the profile.
    if worker.profile.is_none()
        && !cli_in_session
        && !detected.iter().any(|c| c.binary_name == agent_cli_base)
    {
        let ids: Vec<&str> = detected.iter().map(|c| c.binary_name.as_str()).collect();
        return Err(PawError::ConfigError(format!(
            "unknown CLI '{agent_cli_base}'. Detected CLIs: {}.",
            if ids.is_empty() {
                "(none)".to_string()
            } else {
                ids.join(", ")
            }
        )));
    }

    // Refuse before mutating when the new branch derives the same broker agent
    // id as an agent already in the session — the two would share one inbox.
    //
    // Only when the broker is enabled: an agent id exists to address an agent
    // ON the broker, so with it off nothing derives, publishes or routes by
    // one and a shared id has no observable effect.
    if config.broker.enabled {
        let live_branches: Vec<&str> = existing
            .worktrees
            .iter()
            .map(|w| w.branch.as_str())
            .collect();
        if let Some(clash) =
            broker::messages::ensure_distinct_agent_ids(&[branch.as_str()], &live_branches)
        {
            return Err(PawError::ConfigError(clash.to_string()));
        }
    }

    // 4.4 Enforce the session's recorded agent cap BEFORE mutating.
    // layout_for(N+1) errors with the same cap message `start` uses. Whether the
    // grid has a top row comes from the session's own layout record, so a
    // broker-less session (agents from pane 0, rows sharing the full height)
    // re-tiles to its own geometry rather than a dashboard-bearing one.
    check_add_cap(&existing, session_layout)?;

    Ok(AddPlan {
        session: existing,
        paused,
        session_layout,
        config,
        branch,
        spec_entry,
        worker,
    })
}

#[allow(clippy::too_many_lines)]
fn attach_new_agent(
    ctx: &CommandContext,
    opts: &AddOptions,
    out: &mut dyn Output,
) -> Result<AddOutcome, PawError> {
    let repo_root = ctx.repo_root().to_path_buf();

    // 4.5 Take the advisory lock BEFORE reading the session, and hold it for
    // the rest of the critical section, so a session change made by another
    // process before this point is the one this add builds on.
    let _lock = crate::lock::SessionLock::acquire(&repo_root)?;

    let AddPlan {
        session: existing,
        paused,
        session_layout,
        config,
        branch,
        spec_entry,
        worker,
    } = resolve_add(ctx, opts, out)?;
    let AddOptions {
        no_rebase, json, ..
    } = *opts;
    // The session's recorded broker address: its agents were handed that URL.
    let broker_config = match (existing.broker_port, existing.broker_bind.as_ref()) {
        (Some(port), Some(bind)) => crate::config::BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: bind.clone(),
            ..config.broker.clone()
        },
        _ => config.broker.clone(),
    };
    let project = git::project_name(&repo_root);
    let default_sup = SupervisorConfig::default();
    let supervisor_cfg = config.supervisor.as_ref().unwrap_or(&default_sup);
    let agent_cli = worker.cli.clone();
    let agent_profile = CliProfile::resolve(&agent_cli, &config.clis);
    let prev_agent_count = existing.worktrees.len();

    // Never rebase over uncommitted work: a dirty reused worktree attaches on
    // its current HEAD instead, exactly as if --no-rebase had been passed.
    // Checked here rather than left to create_worktree so the notice prints
    // even when the worktree creation that follows fails.
    let (no_rebase, notice) = rebase_choice(&branch, no_rebase, || {
        git::rebase_skip_reason(&repo_root, &branch)
    })?;
    if let Some(notice) = notice {
        out.warn(&notice);
    }

    // Build the shared attach context (mirrors supervisor's loop setup).
    let approval = &worker.approval;
    let strict_guard = config
        .supervisor
        .as_ref()
        .is_none_or(SupervisorConfig::strict_branch_guard);
    let gate_commands = supervisor_cfg.gate_commands();
    let worktree_inputs = crate::skills::WorktreeInputs {
        broker_enabled: broker_config.enabled,
        docs_base_url_configured: config.docs_base_url.is_some(),
        ..Default::default()
    };
    // Resolve the worktree package selection once: the same packages are
    // provisioned into each worktree and injected into its managed block.
    // `docs-fetch` is selected only for an explicitly-configured
    // `docs_base_url`, keeping the exported skill agnostic by default.
    let worktree_packages = crate::skills::resolve_worktree_packages(worktree_inputs, &repo_root)?;
    let session_backends: Vec<crate::specs::SpecBackendKind> = spec_entry
        .as_ref()
        .map(|s| vec![s.backend])
        .unwrap_or_default();

    // The new agent's AGENTS.md should list every peer (existing + new) so its
    // inter-agent ownership rules reflect the full session.
    let mut all_branches: Vec<&str> = existing
        .worktrees
        .iter()
        .map(|w| w.branch.as_str())
        .collect();
    all_branches.push(branch.as_str());
    let worktree_runtime = config.worktree_runtime();

    let attach_ctx = AttachContext {
        repo_root: &repo_root,
        project: &project,
        broker_config: &broker_config,
        agent_cli: &agent_cli,
        approval,
        profile: worker.profile_str(),
        profile_args: worker.profile_args.as_deref(),
        role_skill: worker.role_skill.as_deref(),
        mcp_attached: worker.mcp_attached,
        packages: &worktree_packages,
        gate_commands: &gate_commands,
        session_backends: &session_backends,
        inter_agent_rules_peers: Some(&all_branches),
        strict_guard,
        no_rebase,
        placement: config.worktree_placement(),
        worktree_runtime: &worktree_runtime,
        clis: &config.clis,
        warnings: &std::cell::RefCell::default(),
    };

    // 4.6 Reuse create_worktree + attach_agent to build the new pane's setup.
    // The new agent takes the lowest port slot no live agent holds, so a slot
    // freed by an earlier `git paw remove` is reused instead of climbing.
    let slot = crate::worktree_provision::allocate_slot(&existing.worktrees);
    let AttachedAgent {
        pane,
        prompt,
        entry_point,
        mut entry,
        rebase_skipped,
    } = attach_agent(&attach_ctx, &branch, spec_entry.as_ref(), slot, out).map_err(
        |e| match e {
            PawError::WorktreeError(msg) if msg.starts_with(git::REBASE_FAILED) => {
                PawError::WorktreeError(format!(
                    "{msg}\nhint: run `git paw add {branch} --no-rebase` to attach the branch \
                     without rebasing it."
                ))
            }
            other => other,
        },
    )?;
    // The worktree went dirty between the pre-check and the creation.
    if let Some(reason) = rebase_skipped {
        out.warn(&add_rebase_skip_notice(&branch, &reason));
    }
    // Capture the new worktree's path before `entry` is moved into the
    // session, so we can register it as a live broker watch target below.
    let new_worktree_path = entry.worktree_path.clone();

    // 4.7 Recompute layout_for(N+1) and re-apply (splice the pane + re-tile).
    let grid = add_grid(&existing, session_layout);
    let new_pane_idx = grid.first_agent + prev_agent_count;
    let backend = TmuxBackend::new();
    append_agent_surface(
        &backend,
        &existing,
        &pane,
        grid,
        config.border_affordances_enabled(),
    )?;

    // Rebalance the (possibly newly-full) agent row to equal width on the live
    // window so the added grid matches a start-time grid width-for-width
    // (design D4, G3).
    if let Err(e) = backend.layout(
        &existing.session_name,
        &GridGeometry {
            agent_count: prev_agent_count + 1,
            ..grid
        },
    ) {
        out.warn(&format!(
            "warning: could not rebalance agent-row widths: {e}"
        ));
    }

    // Capture the new agent's terminal into the session's record, the same
    // record its launch named from the saved start time.
    let record = crate::logging::SessionRecord::for_session(config.logging.as_ref(), &existing);
    if let Some(record) = record.as_ref() {
        super::helpers::attach_session_logging(
            &backend,
            &existing.session_name,
            record,
            &[(branch.as_str(), new_pane_idx)],
            out,
        )?;
    }

    // 4.8 Append the branch/pane entry to the session JSON.
    // 4.9 When paused, hold the boot prompt for `resume` instead of submitting.
    if paused {
        entry.pending_boot_prompt = Some(prompt.clone());
        // The entry point cannot precede the prompt it follows, so it waits
        // with it rather than being submitted into a paused pane. Restart
        // submits the prompt, then this once the pane goes idle.
        entry.pending_entry_point.clone_from(&entry_point);
    }
    // Re-read under the session lock and append, so a status change another
    // process recorded meanwhile (a pause, say) is kept. The session lock is
    // held only for this write and the discovery file, never across tmux calls.
    let updated = SessionStore::open()?.update_then(
        &existing.session_name,
        |s| {
            s.worktrees.push(entry);
            Ok(s.clone())
        },
        |saved| {
            write_repo_discovery_file(
                &repo_root,
                &saved.session_name,
                &saved.worktrees,
                grid.first_agent,
                out,
            );
        },
    )?;

    if let Some(record) = record.as_ref()
        && let Some(added) = updated.worktrees.iter().rev().find(|w| w.branch == branch)
        && let Err(e) = record.record_attach(
            &updated,
            added,
            &super::helpers::head_commit,
            std::time::SystemTime::now(),
        )
    {
        out.warn(&format!(
            "warning: session record manifest not updated: {e}"
        ));
    }

    // Register the new worktree as a live broker watch target so the watcher
    // surfaces the agent in `/status` from worktree activity, identical to a
    // start-time agent — even before its CLI self-publishes (capability
    // `broker-live-watch-registration`). Best-effort: a broker that is down
    // or predates `/watch` leaves the agent to self-register via its boot
    // block, exactly as in v0.6.0, so a failure here is logged, not fatal.
    // An agent added `--from-spec` carries its spec id, so the learnings
    // aggregator classifies its conflicts intra- or cross-spec.
    if broker_config.enabled {
        let agent_id = BranchName::new(&branch).agent_id();
        if let Err(e) = broker::publish::register_watch_target_http(
            &broker_config.url(),
            &agent_id,
            new_worktree_path.as_path(),
            &agent_cli,
            spec_entry.as_ref().map(|s| s.id.as_str()),
        ) {
            out.warn(&format!(
                "warning: could not register '{branch}' with the broker watcher: {e}"
            ));
        }
    }

    if paused {
        if !json {
            out.line(&format!(
                "Added '{branch}' to paused session '{}' (pane {new_pane_idx}); it will start \
                 on `git paw start`.",
                updated.session_name
            ));
        }
    } else {
        // Gate boot-block injection on observed CLI readiness, matching the
        // start path (design D1, G1): poll the new pane for its CLI's
        // interactive marker — relaunching a still-bare shell, falling back to
        // injection after the budget — instead of a blind fixed sleep.
        gate_pane_or_fail_on_dialog(
            &backend,
            &updated.session_name,
            new_pane_idx,
            &agent_cli,
            &pane.launch_command,
            &config.clis,
        )?;
        // An agent added at `auto` that started in another mode is removed
        // again; the session and its other agents keep running.
        let mut mode_check = AutoModeCheck::new();
        mode_check.check(
            &backend,
            &updated.session_name,
            new_pane_idx,
            &branch,
            &worker,
            &config.clis,
            out,
        );
        if let Err(e) = mode_check.finish() {
            remove_added_agent(
                &backend,
                &SessionStore::open()?,
                &repo_root,
                &updated.session_name,
                &branch,
                new_worktree_path.as_path(),
                &grid,
                broker_config
                    .enabled
                    .then(|| AddedAgentBroker {
                        url: broker_config.url(),
                        authority: existing.broker_authority.as_deref(),
                    })
                    .as_ref(),
                out,
            );
            return Err(e);
        }
        let delay = agent_profile.submit_delay_ms();
        submit_prompt_to_pane(
            &backend,
            &updated.session_name,
            new_pane_idx,
            &prompt,
            delay,
        );
        super::launch::record_conversation_marker(
            &updated.session_name,
            &[branch.as_str()],
            Some(true),
            out,
        );
        // A declared workflow entry point follows as its own composer line,
        // once this pane goes idle — the same rule the start paths apply.
        if let Some(entry_point) = entry_point {
            submit_entry_points(
                &backend,
                &updated.session_name,
                vec![PendingEntryPoint {
                    pane_index: new_pane_idx,
                    agent_id: BranchName::new(&branch).agent_id().into_string(),
                    entry_point,
                    settle_delay_ms: delay,
                    prompt_profile: agent_profile.compiled_prompt_profile()?,
                }],
                out,
            );
        }
        if !json {
            out.line(&format!(
                "Added '{branch}' to session '{}' (pane {new_pane_idx}).",
                updated.session_name
            ));
        }
    }

    // Reconcile the session JSON against the live panes after the re-tile and
    // surface any agent with no live pane (design D3, G2b) so a dropped/
    // orphaned pane is visible and recoverable rather than silent.
    let reconcile_agents: Vec<(String, std::path::PathBuf)> = updated
        .worktrees
        .iter()
        .map(|w| (w.branch.clone(), w.worktree_path.as_path().to_path_buf()))
        .collect();
    if let Ok(missing) =
        tmux::reconcile_agents_to_panes(updated.session_name.as_str(), &reconcile_agents)
        && !missing.is_empty()
    {
        out.warn(&format!(
            "warning: {} agent(s) in the session JSON have no live tmux pane \
             (JSON↔tmux desync): {}. Recover with `git paw remove <branch>` then \
             `git paw add <branch>`.",
            missing.len(),
            missing.join(", ")
        ));
    }

    Ok(AddOutcome {
        session_name: updated.session_name.into_string(),
        branch,
        pane_index: new_pane_idx,
        cli: agent_cli,
        worktree_path: new_worktree_path.into_path_buf(),
        paused,
        dry_run: false,
        launch_command: pane.launch_command,
    })
}

/// Refuses an add past the agent cap `existing` recorded at launch, whatever
/// the config says now. Whether the grid has a top row comes from the
/// session's own layout record, so a broker-less session re-tiles to its own
/// geometry rather than a dashboard-bearing one.
fn check_add_cap(existing: &session::Session, layout: SessionLayout) -> Result<(), PawError> {
    crate::surface::layout_for(
        existing.worktrees.len() + 1,
        layout.has_top_row(),
        &existing.grid_settings(),
    )
    .map(|_| ())
}

/// The grid `add` appends to: `existing`'s agents as they stand, in rows of
/// the column count the session recorded at launch (the default for a session
/// file that recorded none).
fn add_grid(existing: &session::Session, layout: SessionLayout) -> GridGeometry {
    GridGeometry {
        first_agent: agent_pane_offset(existing),
        agent_count: existing.worktrees.len(),
        has_top_row: layout.has_top_row(),
        agents_per_row: existing.grid_settings().agents_per_row,
        ..Default::default()
    }
}

/// Whether `add` skips `branch`'s rebase, and the notice to print when it
/// skips one the user did not opt out of. `skip_reason` (why the worktree
/// holding `branch` must not be rebased) is asked only when `--no-rebase` is
/// not set, so an opted-out add neither checks the worktree nor prints a notice.
fn rebase_choice(
    branch: &str,
    no_rebase: bool,
    skip_reason: impl FnOnce() -> Result<Option<String>, PawError>,
) -> Result<(bool, Option<String>), PawError> {
    if no_rebase {
        return Ok((true, None));
    }
    Ok(match skip_reason()? {
        Some(reason) => (true, Some(add_rebase_skip_notice(branch, &reason))),
        None => (false, None),
    })
}

/// The stderr notice `add` prints when `branch`'s rebase was skipped.
fn add_rebase_skip_notice(branch: &str, reason: &str) -> String {
    format!(
        "notice: rebase skipped for '{branch}': {reason}. \
         Pass --no-rebase to attach without a rebase."
    )
}

/// Splices `pane` into `existing`'s live grid. A split tmux has no room for
/// is reported with the session's recorded grid settings and the advice that
/// helps a live session.
fn append_agent_surface(
    backend: &dyn TerminalBackend,
    existing: &session::Session,
    pane: &crate::terminal::SurfaceSpec,
    grid: GridGeometry,
    show_labels: bool,
) -> Result<(), PawError> {
    backend
        .spawn_surface(
            &existing.session_name,
            pane,
            &SurfacePlacement::AppendToGrid { grid, show_labels },
        )
        .map(|_| ())
        .map_err(|e| existing.grid_settings().explain_no_space_on_add(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session holding `count` agents, with the grid settings it recorded.
    fn session_of(count: usize, grid: Option<crate::surface::GridSettings>) -> session::Session {
        session::Session {
            worktrees: (0..count)
                .map(|i| session::WorktreeEntry {
                    branch: format!("feat/{i}"),
                    ..session::test_support::worktree_entry()
                })
                .collect(),
            grid,
            ..session::test_support::session()
        }
    }

    /// Scenario "add uses the session's recorded settings": the cap and the
    /// column count come from the session, not from the config.
    #[test]
    fn add_follows_the_grid_the_session_recorded() {
        let recorded = crate::surface::GridSettings {
            max_agents: 12,
            agents_per_row: 3,
            ..crate::surface::GridSettings::default()
        };
        let full = session_of(12, Some(recorded));
        let layout = SessionLayout::of(&full);
        let err = check_add_cap(&full, layout).expect_err("a thirteenth agent is refused");
        assert!(err.to_string().contains("maximum is 12"), "{err}");
        assert!(check_add_cap(&session_of(11, Some(recorded)), layout).is_ok());

        let grid = add_grid(&session_of(4, Some(recorded)), layout);
        assert_eq!((grid.agent_count, grid.agents_per_row), (4, 3));

        let older = add_grid(&session_of(4, None), layout);
        assert_eq!(
            older.agents_per_row,
            crate::surface::DEFAULT_AGENTS_PER_ROW,
            "a session file without a grid adds with the default columns"
        );
    }

    #[test]
    fn the_rebase_is_skipped_with_a_notice_only_over_a_worktree_it_would_harm() {
        let reason = || Ok(Some("its worktree has uncommitted changes".to_string()));

        let (skip, notice) = rebase_choice("feat/a", false, reason).expect("choice");
        assert!(skip);
        let notice = notice.expect("a skipped rebase prints a notice");
        assert!(notice.contains("rebase skipped for 'feat/a'"), "{notice}");
        assert!(notice.contains("--no-rebase"), "{notice}");

        assert_eq!(
            rebase_choice("feat/a", false, || Ok(None)).expect("choice"),
            (false, None),
            "a clean worktree is rebased"
        );
        assert_eq!(
            rebase_choice("feat/a", true, || panic!("--no-rebase checks nothing")).expect("choice"),
            (true, None),
            "--no-rebase skips silently"
        );
        assert!(
            rebase_choice("feat/a", false, || Err(PawError::WorktreeError("x".into()))).is_err()
        );
    }

    /// A split tmux has no room for on `add` names the session's recorded
    /// grid and gives the advice that helps a live session — not the launch
    /// advice to edit `[layout]`, which a running session ignores.
    #[test]
    fn a_no_room_add_names_the_recorded_grid_with_live_session_advice() {
        use crate::terminal::fake::FakeBackend;

        let existing = session::Session {
            session_name: crate::domain::SessionName::from_recorded("paw-proj".to_string()),
            repo_path: std::path::PathBuf::from("/repo"),
            project_name: "proj".to_string(),
            created_at: std::time::SystemTime::UNIX_EPOCH,
            status: SessionStatus::Active,
            worktrees: Vec::new(),
            broker_port: None,
            broker_bind: None,
            broker_log_path: None,
            mode: session::SessionMode::Bare,
            dashboard_pane: None,
            layout: Some(session::PaneLayout::Grid),
            broker_authority: None,
            grid: Some(crate::surface::GridSettings {
                max_agents: 12,
                agents_per_row: 6,
                ..Default::default()
            }),
            ..crate::session::test_support::session()
        };
        let pane = crate::terminal::SurfaceSpec {
            label: "feat/x".to_string(),
            owner: std::path::PathBuf::from("/repo/.git-paw/worktrees/feat-x"),
            launch_command: "claude".to_string(),
            ..Default::default()
        };
        let grid = GridGeometry {
            first_agent: 0,
            agent_count: 5,
            has_top_row: false,
            agents_per_row: 6,
            ..Default::default()
        };
        let fake = FakeBackend::new();
        fake.fail_spawn_surface("no space for a new pane");

        let msg = append_agent_surface(&fake, &existing, &pane, grid, false)
            .expect_err("the split fails")
            .to_string();
        assert!(
            msg.contains("max_agents = 12") && msg.contains("agents_per_row = 6"),
            "names the recorded grid: {msg}"
        );
        assert!(
            msg.contains("git paw remove") && msg.contains("only to a new session"),
            "gives live-session advice: {msg}"
        );
    }

    #[test]
    fn the_add_plan_shows_status_only_for_a_paused_session() {
        for paused in [false, true] {
            let preview = AddPreview {
                session_name: crate::domain::SessionName::from_recorded("paw-proj".to_string())
                    .into_string(),
                paused,
                branch: "feat/x".to_string(),
                worker_label: "routine [claude]".to_string(),
                worktree_display: ".git-paw/worktrees/feat-x".to_string(),
                launch_command: "claude --model small".to_string(),
            };
            let mut expected = vec![
                "Dry run — add plan:",
                "",
                "  Session:  paw-proj",
                "  Status:   paused — the agent starts on the next `git paw start`",
                "",
                "  feat/x → routine [claude] (.git-paw/worktrees/feat-x)",
                "      runs: claude --model small",
            ];
            if !paused {
                expected.remove(3);
            }
            assert_eq!(render_add_plan(&preview), expected, "paused: {paused}");
        }
    }

    /// A broker on a free loopback port that accepts the one request it
    /// receives with `204` and hands back that request's text.
    fn recording_broker() -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_millis(500)))
                .unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
                if request.ends_with(b"}") {
                    break;
                }
            }
            let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
            String::from_utf8_lossy(&request).into_owned()
        });
        (url, handle)
    }

    /// `supervisor-launch`, "A failed auto-mode check undoes only what the
    /// command launched": the added agent is withdrawn from the broker, its
    /// surface is closed and its entry dropped, while the session and the
    /// agent already in it keep running.
    #[test]
    fn add_removes_only_an_agent_that_fell_back_to_manual() {
        use crate::terminal::fake::{FakeBackend, Operation};

        const SESSION: &str = "paw-add-mode";
        let dir = tempfile::TempDir::new().unwrap();
        let store = SessionStore::in_dir(dir.path().join("sessions"));
        let repo = dir.path().join("repo");
        let (kept, added) = (repo.join("feat-a"), repo.join("feat-b"));
        let worktree = |branch: &str, path: &std::path::Path| serde_json::json!({ "branch": branch, "worktree_path": path, "cli": "claude" });
        let session = crate::session::wire::decode_value(serde_json::json!({
            "session_name": SESSION,
            "repo_path": repo,
            "project_name": "repo",
            "created_at": "2026-11-30T10:00:00Z",
            "status": "active",
            "worktrees": [worktree("feat/a", &kept), worktree("feat/b", &added)],
        }))
        .expect("a minimal session parses");
        store.create(&session, |_| {}).expect("receipt saved");
        let fake = FakeBackend::new();
        let kept_surface = fake.add_surface(SESSION, 0, Some(&kept));
        let added_surface = fake.add_surface(SESSION, 1, Some(&added));
        fake.script_screens(&added_surface, &[Some("⏸ manual mode on")]);
        let session_name = crate::domain::SessionName::from_recorded(SESSION.to_string());
        let worker =
            crate::worker::WorkerLaunch::plain("claude", crate::config::ApprovalLevel::Auto);
        let mut out = crate::commands::CaptureOutput::default();
        let (url, broker) = recording_broker();

        let mut check = AutoModeCheck::new();
        let passed = check.check(
            &fake,
            &session_name,
            1,
            "feat/b",
            &worker,
            &std::collections::HashMap::<String, crate::config::CustomCli>::new(),
            &mut out,
        );
        let result = check.finish();
        remove_added_agent(
            &fake,
            &store,
            &repo,
            &session_name,
            "feat/b",
            &added,
            &GridGeometry {
                first_agent: 0,
                agent_count: 1,
                ..Default::default()
            },
            Some(&AddedAgentBroker {
                url,
                authority: Some("secret"),
            }),
            &mut out,
        );

        assert!(!passed);
        let err = result.expect_err("add fails");
        assert_eq!(err.exit_code(), crate::error::exit_code::ERROR);
        assert!(
            err.to_string().contains("'feat/b' started in manual mode"),
            "{err}"
        );
        let ops = fake.operations();
        assert!(ops.contains(&Operation::Kill(added_surface)), "{ops:?}");
        assert!(!ops.contains(&Operation::Kill(kept_surface)), "{ops:?}");
        assert!(
            !ops.iter()
                .any(|op| matches!(op, Operation::CloseSession(_))),
            "the session keeps running: {ops:?}"
        );
        let saved = crate::session::load_session_from(&session_name, store.dir())
            .expect("receipt reads")
            .expect("receipt exists");
        let branches: Vec<_> = saved.worktrees.iter().map(|w| w.branch.as_str()).collect();
        assert_eq!(branches, ["feat/a"]);
        assert_eq!(saved.status, crate::session::SessionStatus::Active);
        let request = broker.join().unwrap();
        assert!(request.starts_with("DELETE /watch "), "{request}");
        assert!(request.contains(&added.display().to_string()), "{request}");
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }
}
