//! `git paw start` and `git paw start --from-specs` — the session-launch
//! orchestration: fresh launch, recover, restart-from-pause, and the
//! spec-driven launch path.
//!
//! `supervisor` lives in [`super::supervisor`]. A launch never attaches
//! the terminal: it returns a [`LaunchOutcome`] and the caller attaches,
//! prints the detached hint, or reattaches-or-refuses.

use crate::domain::BranchName;
use crate::domain::SessionName;
use std::path::Path;
use std::time::SystemTime;

use crate::broker;
use crate::config::{self, PawConfig, SupervisorConfig};
use crate::detect;
use crate::error::PawError;
use crate::git;
use crate::interactive;
use crate::session::store::SessionStore;
use crate::session::{self, Session, SessionMode, SessionStatus, WorktreeEntry};
use crate::surface::{SessionLayout, resolve_agent};
use crate::terminal::tmux::TmuxBackend;
use crate::terminal::{SessionPlan, SurfacePlacement, SurfaceSpec, TerminalBackend};
use crate::tmux;

use super::CommandContext;
use super::Output;
use super::entry_points::{PendingEntryPoint, submit_entry_points};
use super::helpers::{
    agent_pane_offset, config_to_custom_defs, dashboard_command, launch_session,
    register_agents_with_host, session_has_live_agents, start_broker_host, to_interactive_cli,
    warn_if_broker_is_exposed, write_launch_record,
};
use super::launch::{
    AutoModeCheck, LaunchOutcome, LaunchWarnings, build_task_prompt, compose_launch_prompt,
    dry_run_launch_line, gate_pane_or_fail_on_dialog, render_role_skill, submit_prompt_to_pane,
    worker_label, write_repo_discovery_file, write_repo_discovery_file_with_agents,
};
use super::purge::created_branch_base;
use super::recover::recover_session_detached;
use super::resume_summary;
use super::spec_mode::{SpecMode, apply_spec_mode};
use super::supervisor::{SupervisorOptions, supervisor};
use crate::agent_cli::{LaunchSession, resolve_for_launch};

/// Options for [`start`]: the `git paw start` flags, plus the picker the
/// branch and CLI selection runs through when the flags leave it open.
///
/// The booleans mirror command-line flags one for one; re-encoding them as
/// enums would only hide which flag a branch reacts to.
#[allow(clippy::struct_excessive_bools)]
pub struct StartOptions<'a> {
    /// `--cli`.
    pub cli: Option<String>,
    /// `--profile`.
    pub profile: Option<String>,
    /// `--branches`.
    pub branches: Option<Vec<String>>,
    /// `--dry-run`: print the plan, create nothing.
    pub dry_run: bool,
    /// `--preset`.
    pub preset: Option<String>,
    /// `--no-supervisor`: skip the config-driven supervisor handoff.
    pub no_supervisor: bool,
    /// `--no-rebase`.
    pub no_rebase: bool,
    /// `--max-agents`: this launch's agent cap, over `[layout] max_agents`.
    pub max_agents: Option<usize>,
    /// `--dashboard`: open the dashboard whatever the config says.
    pub dashboard: bool,
    /// The caller's branch / CLI picker. The command never prompts itself.
    pub prompter: &'a dyn interactive::Prompter,
}

/// Smart start: revive an existing session (restart if paused, recover if
/// stopped, report one already running), or launch fresh. Never attaches:
/// the returned [`LaunchOutcome`] says what the caller owes the terminal.
///
/// # Errors
///
/// Returns an error when no CLI or branch can be resolved, the config cannot
/// be loaded, the broker port is held by another repository, or any launch
/// step fails.
#[allow(clippy::too_many_lines)]
pub fn start(
    ctx: &CommandContext,
    opts: StartOptions<'_>,
    out: &mut dyn Output,
) -> Result<LaunchOutcome, PawError> {
    let StartOptions {
        cli: cli_flag,
        profile: profile_flag,
        branches: branches_flag,
        dry_run,
        preset,
        no_supervisor,
        no_rebase,
        max_agents,
        dashboard,
        prompter,
    } = opts;
    let preset = preset.as_deref();
    let repo_root = ctx.repo_root().to_path_buf();

    // Load the config now so its warnings are shown even when this launch
    // revives an existing session and returns early. A config error is
    // reported later, where the launch has always reported it.
    let _ = ctx.config(out);

    // Check for existing session (skip reattach/recovery during dry-run).
    let existing_session = existing_session_for_start(&repo_root, dry_run, out)?;
    if let ExistingSession::Resume {
        session: existing,
        effective,
    } = &existing_session
    {
        let has_selection = branches_flag.is_some();
        if let Some(outcome) = handle_existing_session(
            &repo_root,
            existing,
            effective,
            has_selection,
            max_agents,
            out,
        )? {
            return Ok(outcome);
        }
    }

    // Fresh launch (or dry-run preview)
    tmux::ensure_tmux_installed()?;
    let config = ctx.config(out)?.clone();

    // Refuse a port held by another repository's broker as soon as the config
    // is known — before the branch and CLI pickers, so the user is never asked
    // to make choices for a launch that cannot proceed. Every agent pane would
    // otherwise be handed a GIT_PAW_BROKER_URL pointing into that other
    // repository's broker. A dry run creates nothing, so it never probes.
    if !dry_run {
        broker::resolve_start_port(&config.broker, &repo_root)?;
    }

    // Supervisor mode: when the supervisor section is enabled in config, hand
    // off to the auto-start flow that launches all coding agents under a
    // supervisor CLI. The supervisor is responsible for verification and merge.
    // --no-supervisor explicitly overrides this so a user can skip the auto-start
    // flow without editing config.
    if !no_supervisor && config.coordinated_by_default() {
        // This config-driven handoff is only reachable when `--unattended` was
        // NOT passed: `--unattended` resolves supervisor mode active in the
        // dispatch, which routes straight to `supervisor` and never falls
        // through to `start`. So the drive loop is off (`unattended: false`)
        // on this path.
        return supervisor(
            ctx,
            SupervisorOptions {
                cli: cli_flag,
                profile: profile_flag,
                branches: branches_flag,
                spec_mode: SpecMode::None,
                specs_format: None,
                dry_run,
                force: false,
                no_rebase,
                max_agents,
                unattended: false,
                dashboard,
                prompter,
                interactive: false,
            },
            out,
        );
    }
    let has_dashboard =
        super::launch::launch_has_dashboard(dashboard, &config, config.broker.enabled)?;

    let custom_defs = config_to_custom_defs(&config);

    // Resolve branches and CLI from preset or flags/interactive
    let (resolved_cli, resolved_branches) = if let Some(preset_name) = preset {
        let p = config
            .get_preset(preset_name)
            .ok_or_else(|| PawError::ConfigError(format!("preset '{preset_name}' not found")))?;
        (Some(p.cli.clone()), Some(p.branches.clone()))
    } else {
        (cli_flag, branches_flag)
    };

    // Detect available CLIs
    let detected = detect::detect_clis(&custom_defs);
    if detected.is_empty() {
        return Err(PawError::NoCLIsFound);
    }
    let available = |cli: &str| detected.iter().any(|c| c.binary_name == cli);

    // A preset's CLI launches without a prompt, so an absent one refuses.
    if let (Some(preset_name), None, Some(cli)) = (preset, &profile_flag, &resolved_cli)
        && let Some(id) = cli.split_whitespace().next()
        && !available(id)
    {
        return Err(crate::worker::absent_cli_error(
            id,
            &format!("[presets.{preset_name}].cli"),
        ));
    }

    // The worker: --profile / --cli for every branch, else the preset's CLI,
    // else the picker starting on default_profile, else default_cli.
    let start_worker = match crate::worker::resolve_start_worker(
        &config,
        profile_flag.as_deref(),
        resolved_cli.as_deref(),
        None,
    )? {
        crate::worker::StartWorker::Picker { default } => {
            let (default, notice) = crate::worker::available_default(&config, default, available);
            if let Some(notice) = notice {
                out.warn(&notice);
            }
            crate::worker::StartWorker::Picker { default }
        }
        fixed @ crate::worker::StartWorker::Fixed(_) => fixed,
    };

    // List branches
    let all_branches = git::list_branches(&repo_root)?;

    // Interactive selection (or skip via flags)
    let interactive_clis: Vec<interactive::CliInfo> =
        detected.iter().map(to_interactive_cli).collect();
    let worker_profiles = interactive::ProfileInfo::workers(&config);
    let (worker_flag, worker_default) = match &start_worker {
        crate::worker::StartWorker::Fixed(choice) => (Some(choice), None),
        crate::worker::StartWorker::Picker { default } => (None, default.as_ref()),
    };
    let selection = interactive::run_selection(
        prompter,
        &all_branches,
        &interactive::WorkerOptions {
            clis: &interactive_clis,
            profiles: &worker_profiles,
            default: worker_default,
        },
        worker_flag,
        resolved_branches.as_deref(),
    )?;
    crate::worker::ensure_profile_clis_resolve(
        &config,
        selection.mappings.iter().map(|(_, choice)| choice),
        available,
    )?;
    let worker_default_level = config
        .supervisor
        .clone()
        .unwrap_or_default()
        .worker_approval();
    let workers = selection
        .mappings
        .iter()
        .map(|(_, choice)| {
            crate::worker::WorkerLaunch::resolve(choice, &config, worker_default_level)
        })
        .collect::<Result<Vec<_>, _>>()?;

    // Refuse before anything is created when two of the session's branches
    // derive the same broker agent id — they would share one inbox. Ahead of
    // the dry run too, so a previewed plan is one that could actually launch.
    //
    // Only when the broker is enabled: an agent id exists to address an agent
    // ON the broker, so with it off nothing derives, publishes or routes by
    // one and a shared id has no observable effect. Refusing anyway would
    // reject launches a broker-less session has always accepted.
    if config.broker.enabled {
        let session_branches: Vec<&str> = selection
            .mappings
            .iter()
            .map(|(branch, _)| branch.as_str())
            .collect();
        if let Some(clash) = broker::messages::ensure_distinct_agent_ids(&session_branches, &[]) {
            return Err(PawError::ConfigError(clash.to_string()));
        }
    }

    // Dry run — print plan and exit without creating worktrees
    let project = git::project_name(&repo_root);
    let mouse = config.mouse.unwrap_or(true);

    // Resolve a unique session name (handles cross-repo collisions)
    let session_name = tmux::resolve_session_name(&project)?;

    if dry_run {
        if let ExistingSession::DryRun(existing) = &existing_session {
            out.warn(&format!(
                "warning: session '{}' already exists — purge it before starting a new one\n",
                existing.session_name
            ));
        }
        out.line("Dry run — session plan:\n");
        out.line(&format!("  Session:  {session_name}"));
        out.line(&format!("  Mouse:    {}", if mouse { "on" } else { "off" }));
        out.line("");
        let mut warnings = LaunchWarnings::default();
        // Resolve all launch lines first, so a refusal is reported before any
        // worker header is printed.
        let launch_lines = workers
            .iter()
            .map(|worker| dry_run_launch_line(worker, &config.clis, &repo_root, &mut warnings, out))
            .collect::<Result<Vec<_>, _>>()?;
        for (((branch, _), worker), launch_line) in
            selection.mappings.iter().zip(&workers).zip(&launch_lines)
        {
            let wt = git::worktree_display_path(&repo_root, branch, config.worktree_placement())?;
            out.line(&format!(
                "  {branch} \u{2192} {} ({wt})",
                worker_label(worker)
            ));
            out.line(launch_line);
        }
        return Ok(LaunchOutcome::Done);
    }

    // Create worktrees and build tmux session
    // Prune stale worktree registrations from previous sessions
    git::prune_worktrees(&repo_root)?;

    // The port the broker binds: pinned, or the per-repository default
    // stepped past a port another service holds.
    let broker_config = broker::resolve_start_port(&config.broker, &repo_root)?;
    // Warn before the session exists: the dashboard pane prints the same
    // warning but immediately switches to the alternate screen.
    warn_if_broker_is_exposed(&broker_config, out);

    // The grid settings this launch builds and records, resolved once.
    let grid = config.grid_settings(max_agents);

    // Enforce the agent cap BEFORE creating any worktree, as `supervisor`
    // and `add` do. The grid builder does not check it (recovery rebuilds
    // past a lowered cap), and a later refusal would leave the worktrees the
    // loop below creates without a session.
    crate::surface::layout_for(selection.mappings.len(), has_dashboard, &grid)?;

    let backend = TmuxBackend::new();
    // Broker: a dashboard surface and the broker URL in the session env.
    let mut plan = bare_plan(
        &session_name,
        mouse,
        config.border_affordances_enabled(),
        &broker_config,
        has_dashboard,
        &repo_root,
        grid,
    );

    let mut worktree_entries = Vec::new();

    // Install the bundled packages at the repository root before any pane
    // (a fresh clone gets its root helpers without `git paw init`); only
    // missing or differing files are written.
    crate::init::refresh_root_scripts(&repo_root, &config)?;
    warn_tracked_generated(&repo_root, out);

    // Resolve the worktree package selection once: the same packages are
    // provisioned into each worktree and injected into its managed block.
    let worktree_inputs = crate::skills::WorktreeInputs {
        broker_enabled: broker_config.enabled,
        docs_base_url_configured: config.docs_base_url.is_some(),
        ..Default::default()
    };
    let worktree_packages = crate::skills::resolve_worktree_packages(worktree_inputs, &repo_root)?;

    let worktree_runtime = config.worktree_runtime();

    // Approval flags resolve per worker (supervisor-config: resolved approval
    // flags apply on every worker-launch path, bare `start` included): a
    // worker profile's `approval`, else `agent_approval`. No `[supervisor]`
    // section is required — a bare launch has no supervisor at all, so the
    // default falls back to `SupervisorConfig`'s (`agent_approval = "auto"`)
    // exactly as `add` does.
    //
    // Resolve every CLI record before any worktree exists, so an ambiguous
    // PATH shim, a disabled native sandbox, or a profile whose CLI or role
    // skill is unavailable refuses the launch with nothing created. Each
    // warning prints as its CLI resolves, so an earlier CLI's warning still
    // shows when a later one is refused.
    let mut warnings = LaunchWarnings::default();
    let profiles = workers
        .iter()
        .map(|worker| {
            worker
                .resolve_for_launch(&config.clis, &repo_root)
                .map(|resolved| warnings.admit(resolved, out))
        })
        .collect::<Result<Vec<_>, _>>()?;

    for (((branch, _), worker), profile) in selection.mappings.iter().zip(&workers).zip(&profiles) {
        let cli = &worker.cli;
        let wt = git::create_worktree(&repo_root, branch, !no_rebase, config.worktree_placement())?;
        if let Some(reason) = &wt.rebase_skipped {
            out.warn(&super::launch::rebase_skip_notice(branch, reason));
        }

        // Provision runtime state (declared env copies, this agent's port
        // block, the `on_create` hook) after the worktree exists and before its
        // pane is built, so the agent's CLI starts against a fully provisioned
        // checkout. Each agent takes the lowest slot no already-created peer
        // holds.
        let slot = crate::worktree_provision::allocate_slot(&worktree_entries);
        let provisioned = crate::worktree_provision::provision_worktree(
            &repo_root,
            &wt.path,
            branch,
            &worktree_runtime,
            slot,
        )?;
        for warning in &provisioned.warnings {
            out.warn(&format!("warning: {branch}: {warning}"));
        }
        if let Some(summary) = provisioned.hook_summary() {
            out.line(&format!("  {branch}: {summary}"));
        }

        // Provision the selected packages — the helper the agent's boot block
        // invokes included — into this worktree's `.git-paw/skills/` (with
        // the `.git-paw/scripts/` compatibility copies), rendered for this
        // agent, and inject the same packages' skill text. A fresh worktree
        // checkout has none (the directories are gitignored). The bare path
        // has no resolved spec backends, so SPEC_PATH_DOCTRINE renders its
        // sentinel.
        let broker_url = broker_config.url();
        let render_inputs = crate::skills::RenderInputs {
            branch,
            root: false,
            broker_url: &broker_url,
            project: &project,
            gates: crate::skills::GateCommands::default(),
            backends: &[],
            family: profile.family(),
        };
        crate::init::provision_worktree_helpers(&wt.path, &worktree_packages, &render_inputs)?;
        let rendered_skill =
            crate::skills::render_worktree_skills(&worktree_packages, &render_inputs);
        let role_skill = render_role_skill(worker, &repo_root, &render_inputs)?;
        let assignment = crate::agents::WorktreeAssignment {
            branch: branch.clone(),
            cli: cli.clone(),
            spec_content: None,
            owned_files: None,
            role_skill,
            skill_content: rendered_skill,
            skill_packages: worktree_packages.iter().map(|r| r.package).collect(),
            inter_agent_rules: None,
            ..Default::default()
        };
        crate::agents::setup_worktree_agents_md(&repo_root, &wt.path, &assignment)?;

        if broker_config.enabled {
            let agent_id = BranchName::new(branch).agent_id().into_string();
            let strict_guard = config
                .supervisor
                .as_ref()
                .is_none_or(SupervisorConfig::strict_branch_guard);
            crate::agents::install_git_hooks(
                &wt.path,
                &broker_config.url(),
                &agent_id,
                branch,
                strict_guard,
            )?;
            // A fresh start has no verification in flight: a freeze marker
            // left by a crashed orchestrator would block the worker forever.
            crate::freeze::clear_for_fresh_launch(&wt.path);
        }

        plan.surfaces.push(SurfaceSpec {
            label: branch.clone(),
            owner: wt.path.clone(),
            launch_command: profile.launch_command(&worker.approval, LaunchSession::None),
            ..Default::default()
        });

        worktree_entries.push(WorktreeEntry {
            branch: branch.clone(),
            worktree_path: crate::domain::WorktreePath::new(wt.path),
            cli: cli.clone(),
            profile: worker.profile_str().map(str::to_string),
            branch_created: wt.branch_created,
            base_branch: created_branch_base(&repo_root, wt.branch_created),
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: provisioned.runtime_slot,
            cli_session_id: None,
            conversation_started: None,
            // Bare launch: no spec drove this branch.
            spec_id: None,
        });
    }

    // Every reserved-index fact for this launch — the logging offset below,
    // the recorded `dashboard_pane`, the discovery-file offset and the
    // boot-block pane targets — comes from this one layout record.
    let layout = SessionLayout::planned(SessionMode::Bare, broker_config.enabled, has_dashboard);

    // The per-session broker authority credential, minted before anything
    // is launched; the host gets it through the one-shot hand-off file and
    // the receipt saved below persists the same value.
    let authority = if broker_config.enabled {
        Some(session::mint_authority()?)
    } else {
        None
    };

    // Open the session, attach session logging (no-op unless `[logging]
    // enabled`) at the layout's agent offset, and even the grid's columns.
    // The session record is named from the start time the receipt saves.
    let created_at = SystemTime::now();
    let record = crate::logging::SessionRecord::when_enabled(
        config.logging.as_ref(),
        &repo_root,
        &session_name,
        created_at,
    );
    launch_session(&backend, &plan, &layout, record.as_ref(), out)?;

    // Bring the broker host up in its detached service surface, wait for it
    // to answer as this repository's broker, and register every agent with
    // it — before the receipt is saved, so a host that never answers fails the
    // launch with persisted session state untouched, and before any boot
    // prompt is injected.
    if broker_config.enabled {
        // A host that fails takes the half-launched session down with it: no
        // receipt names that session, so nothing else could stop it.
        if let Err(e) = start_broker_host(
            &backend,
            &session_name,
            &repo_root,
            &broker_config,
            &session::broker_log_path(&session_name)?,
            authority.as_deref(),
        ) {
            let _ = backend.close_session(&session_name);
            return Err(e);
        }
        register_agents_with_host(&broker_config.url(), &worktree_entries, out);
    }

    // Save session state and write the per-repo discovery file BEFORE
    // gating/injecting — matching the supervisor path's order (save, then
    // gate). A stuck dialog fails the gate-and-inject step below with `?`,
    // but the session and worktrees it already created must still be
    // discoverable: `git paw stop`/`purge` need the saved session, and
    // `sweep.sh` needs the discovery file, so a user can clean up or re-run
    // without the next launch forking a parallel `paw-<project>-2` session.
    let mut state = Session {
        session_name: session_name.clone(),
        repo_path: repo_root,
        project_name: project,
        created_at,
        status: SessionStatus::Active,
        worktrees: worktree_entries,
        broker_port: None,
        broker_bind: None,
        broker_log_path: None,
        mode: SessionMode::Bare,
        // The layout already answers `None` for a broker-less launch, so this
        // needs no broker guard of its own.
        dashboard_pane: layout.recorded_dashboard_pane(),
        layout: layout.recorded_pane_layout(),
        broker_authority: authority,
        grid: Some(grid),
        orchestrator_invocations: Vec::new(),
    };

    if broker_config.enabled {
        state.broker_port = Some(broker_config.url_port());
        state.broker_bind = Some(broker_config.bind.clone());
        state.broker_log_path = Some(session::broker_log_path(&state.session_name)?);
    }

    // The discovery file is written under the session lock, right after
    // the session file it is derived from.
    SessionStore::open()?.create(&state, |saved| {
        // Write the per-repo discovery file sweep.sh reads. Coding agents
        // start at pane 1 when the launch has a dashboard, else at pane 0.
        write_repo_discovery_file(
            &saved.repo_path,
            &saved.session_name,
            &saved.worktrees,
            layout.first_agent_index(),
            out,
        );
    })?;
    write_launch_record(record.as_ref(), &state, out);

    // Pre-fill the boot block for manual broker mode (without supervisor).
    // The argv shape is determined by `tmux::build_boot_inject_args` so the
    // call shape (literal mode, no trailing Enter, `-l` before `-t`) has a
    // single source of truth that tests can verify directly.
    //
    // No human types a spec here, so the pre-fill carries no task prose — but
    // it still ends with the worktree rule naming this pane's own worktree
    // root (`boot-block`, "Launch prompts name the agent's worktree root"),
    // which is why it goes through `compose_launch_prompt` rather than
    // injecting the boot block raw. The user's task is appended after it and
    // submitted by hand, so no `Enter` is sent.
    //
    // Gated on launch-readiness first (`tmux-orchestration`'s Launch-readiness
    // gate requirement applies uniformly to the start-time path): a pane still
    // showing an unanswered first-run trust/bypass dialog MUST NOT receive the
    // boot block on top of it, so the launch fails loudly instead.
    //
    // Every worker launched at `auto` is checked for the mode it started in,
    // with or without a broker; one that started in another mode gets no
    // pre-fill, and the session is stopped once every worker is checked.
    let mut mode_check = AutoModeCheck::new();
    for (idx, (((branch, _), worker), profile)) in selection
        .mappings
        .iter()
        .zip(&workers)
        .zip(&profiles)
        .enumerate()
    {
        let pane_idx = layout.agent_index(idx);
        // Without a broker the gate still runs for a worker whose mode is
        // checked: the mode shows only once the CLI is ready, past any
        // first-run dialog.
        let mode_checked =
            worker.approval == config::ApprovalLevel::Auto && profile.mode_markers().is_some();
        if broker_config.enabled || mode_checked {
            let cli_command = profile.launch_command(&worker.approval, LaunchSession::None);
            gate_pane_or_fail_on_dialog(
                &backend,
                &session_name,
                pane_idx,
                &worker.cli,
                &cli_command,
                &config.clis,
            )?;
        }
        if !mode_check.check(
            &backend,
            &session_name,
            pane_idx,
            branch,
            worker,
            &config.clis,
            out,
        ) || !broker_config.enabled
        {
            continue;
        }
        let boot_block = crate::skills::build_boot_block(
            branch,
            &broker_config.url(),
            profile,
            worker.mcp_attached,
        );
        let prefill = compose_launch_prompt(
            Some(&boot_block),
            None,
            state.worktrees[idx].worktree_path.as_path(),
        );

        let _ = backend.prefill_text(&backend.surface_at(&session_name, pane_idx), &prefill);
    }
    mode_check.finish_start(
        &backend,
        &SessionStore::open()?,
        &state.repo_path,
        &session_name,
        out,
    )?;

    // The caller attaches (or prints the hint when stdin is non-TTY).
    Ok(LaunchOutcome::Attach {
        session_name,
        resume: Vec::new(),
    })
}

/// The bare launch plan before any agent surface is added: a dashboard
/// surface at the repository root when the launch has one, the broker URL in
/// the session environment when the broker is enabled, plus `NO_COLOR` when
/// it is set at launch.
fn bare_plan(
    session_name: &SessionName,
    mouse: bool,
    show_labels: bool,
    broker_config: &config::BrokerConfig,
    has_dashboard: bool,
    repo_root: &Path,
    grid: crate::surface::GridSettings,
) -> SessionPlan {
    let broker = broker_config.enabled;
    SessionPlan {
        name: session_name.clone(),
        mode: SessionMode::Bare,
        dashboard: has_dashboard.then(|| SurfaceSpec {
            label: "dashboard".to_string(),
            owner: repo_root.to_path_buf(),
            launch_command: dashboard_command(),
            ..Default::default()
        }),
        surfaces: Vec::new(),
        root: repo_root.to_path_buf(),
        env: broker
            .then(|| ("GIT_PAW_BROKER_URL".to_string(), broker_config.url()))
            .into_iter()
            .chain(crate::terminal_env::launch_no_color_entry())
            .collect(),
        mouse,
        show_labels,
        grid,
    }
}

/// Options for [`start_with_specs`]: the `git paw start --specs` /
/// `--from-all-specs` flags, plus the caller's picker and whether it can ask.
///
/// The booleans mirror command-line flags one for one; re-encoding them as
/// enums would only hide which flag a branch reacts to.
#[allow(clippy::struct_excessive_bools)]
pub struct StartWithSpecsOptions<'a> {
    /// `--cli`.
    pub cli: Option<String>,
    /// `--profile`.
    pub profile: Option<String>,
    /// Which discovered specs to launch.
    pub spec_mode: SpecMode,
    /// `--specs-format`.
    pub specs_format: Option<crate::specs::SpecBackendKind>,
    /// `--dry-run`: print the plan, create nothing.
    pub dry_run: bool,
    /// `--force`: launch despite uncommitted spec changes.
    pub force: bool,
    /// `--no-rebase`.
    pub no_rebase: bool,
    /// `--max-agents`: this launch's agent cap, over `[layout] max_agents`.
    pub max_agents: Option<usize>,
    /// `--dashboard`: open the dashboard whatever the config says.
    pub dashboard: bool,
    /// The caller's spec / CLI picker. The command never prompts itself.
    pub prompter: &'a dyn interactive::Prompter,
    /// Whether the caller can ask at all (an interactive terminal). The bare
    /// `--specs` picker is refused without one.
    pub interactive: bool,
}

/// Launches a session from spec files instead of interactive branch
/// selection — or revives an existing session, as [`start`] does.
///
/// # Errors
///
/// Returns an error when the config cannot be loaded, the specs cannot be
/// scanned or resolved, or any launch step fails.
#[allow(clippy::too_many_lines)]
pub fn start_with_specs(
    ctx: &CommandContext,
    opts: StartWithSpecsOptions<'_>,
    out: &mut dyn Output,
) -> Result<LaunchOutcome, PawError> {
    let StartWithSpecsOptions {
        cli,
        profile,
        spec_mode,
        specs_format,
        dry_run,
        force,
        no_rebase,
        max_agents,
        dashboard,
        prompter,
        interactive,
    } = opts;
    let cli_flag = cli.as_deref();
    let spec_mode = &spec_mode;
    let specs_format_override = specs_format;
    let repo_root = ctx.repo_root().to_path_buf();

    // Load the config now so its warnings are shown even when this launch
    // revives an existing session and returns early. A config error is
    // reported later, where the launch has always reported it.
    let _ = ctx.config(out);

    // Check for existing session (skip reattach/recovery during dry-run).
    let existing_session = existing_session_for_start(&repo_root, dry_run, out)?;
    if let ExistingSession::Resume {
        session: existing,
        effective,
    } = &existing_session
    {
        let has_selection = *spec_mode != SpecMode::None;
        if let Some(outcome) = handle_existing_session(
            &repo_root,
            existing,
            effective,
            has_selection,
            max_agents,
            out,
        )? {
            return Ok(outcome);
        }
    }

    // Fresh launch from specs (or dry-run preview)
    tmux::ensure_tmux_installed()?;
    let config = ctx.config(out)?.clone();
    let has_dashboard =
        super::launch::launch_has_dashboard(dashboard, &config, config.broker.enabled)?;

    // Scan for pending specs (honouring `--specs-format` override; for
    // SpecMode::All, the format's wave), then apply the spec-mode filter
    // (Picker / Narrow).
    let discovered = super::spec_mode::discover_specs(
        spec_mode,
        &config,
        &repo_root,
        specs_format_override,
        out,
    )?;
    if discovered.is_empty() {
        out.line("No pending specs found.");
        return Ok(LaunchOutcome::Done);
    }
    let specs = apply_spec_mode(spec_mode, discovered, prompter, interactive)?;
    if specs.is_empty() {
        out.line("No pending specs found.");
        return Ok(LaunchOutcome::Done);
    }

    super::spec_mode::refuse_uncommitted_specs(
        &config,
        &repo_root,
        specs_format_override,
        &specs,
        force,
        dry_run,
        out,
    )?;

    // Detect available CLIs
    let custom_defs = config_to_custom_defs(&config);
    let detected = detect::detect_clis(&custom_defs);
    if detected.is_empty() {
        return Err(PawError::NoCLIsFound);
    }

    // Resolve CLI / worker-profile assignments for specs
    let interactive_clis: Vec<interactive::CliInfo> =
        detected.iter().map(to_interactive_cli).collect();
    let worker_flag = match profile.as_deref() {
        Some(name) => Some(crate::worker::profile_flag_choice(&config, name)?),
        None => cli_flag.map(crate::worker::WorkerChoice::cli),
    };
    let choices = interactive::resolve_cli_for_specs(
        &specs,
        worker_flag.as_ref(),
        &config,
        &interactive_clis,
        prompter,
    )?;
    crate::worker::ensure_profile_clis_resolve(
        &config,
        choices.iter().map(|(_, choice)| choice),
        |cli: &str| detected.iter().any(|c| c.binary_name == cli),
    )?;
    let worker_default_level = config
        .supervisor
        .clone()
        .unwrap_or_default()
        .worker_approval();
    let mappings = choices
        .into_iter()
        .map(|(branch, choice)| {
            crate::worker::WorkerLaunch::resolve(&choice, &config, worker_default_level)
                .map(|worker| (branch, worker))
        })
        .collect::<Result<Vec<_>, _>>()?;

    // Build a lookup from branch to spec for prompt/owned_files
    let spec_by_branch: std::collections::HashMap<&str, &crate::specs::SpecEntry> =
        specs.iter().map(|s| (s.branch.as_str(), s)).collect();

    let project = git::project_name(&repo_root);
    let mouse = config.mouse.unwrap_or(true);
    let session_name = tmux::resolve_session_name(&project)?;

    // Dry run — print plan and exit
    if dry_run {
        if let ExistingSession::DryRun(existing) = &existing_session {
            out.warn(&format!(
                "warning: session '{}' already exists — purge it before starting a new one\n",
                existing.session_name
            ));
        }
        out.line("Dry run — session plan (from specs):\n");
        out.line(&format!("  Session:  {session_name}"));
        out.line(&format!("  Mouse:    {}", if mouse { "on" } else { "off" }));
        out.line("");
        let mut warnings = LaunchWarnings::default();
        let launch_lines = mappings
            .iter()
            .map(|(_, worker)| {
                dry_run_launch_line(worker, &config.clis, &repo_root, &mut warnings, out)
            })
            .collect::<Result<Vec<_>, _>>()?;
        for ((branch, worker), launch_line) in mappings.iter().zip(&launch_lines) {
            let wt = git::worktree_display_path(&repo_root, branch, config.worktree_placement())?;
            out.line(&format!(
                "  {branch} \u{2192} {} ({wt})",
                worker_label(worker)
            ));
            out.line(launch_line);
        }
        return Ok(LaunchOutcome::Done);
    }

    launch_spec_session(
        &repo_root,
        &config,
        &mappings,
        &spec_by_branch,
        &project,
        mouse,
        no_rebase,
        has_dashboard,
        config.grid_settings(max_agents),
        out,
    )
}

/// Creates worktrees, sets up AGENTS.md and builds the tmux session; the
/// caller attaches from the returned outcome.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn launch_spec_session(
    repo_root: &std::path::Path,
    config: &PawConfig,
    mappings: &[(String, crate::worker::WorkerLaunch)],
    spec_by_branch: &std::collections::HashMap<&str, &crate::specs::SpecEntry>,
    project: &str,
    mouse: bool,
    no_rebase: bool,
    has_dashboard: bool,
    grid: crate::surface::GridSettings,
    out: &mut dyn Output,
) -> Result<LaunchOutcome, PawError> {
    let session_name = tmux::resolve_session_name(project)?;

    // Refuse before anything is created when two of the session's branches
    // derive the same broker agent id — they would share one inbox. Gated on
    // the broker being enabled for the reason given in `start`.
    if config.broker.enabled {
        let session_branches: Vec<&str> =
            mappings.iter().map(|(branch, _)| branch.as_str()).collect();
        if let Some(clash) = broker::messages::ensure_distinct_agent_ids(&session_branches, &[]) {
            return Err(PawError::ConfigError(clash.to_string()));
        }
    }

    // Prune stale worktree registrations from previous sessions
    git::prune_worktrees(repo_root)?;

    // See `start`: the port is chosen, and a pinned port's clash caught,
    // before any pane exists.
    let broker_config = broker::resolve_start_port(&config.broker, repo_root)?;
    // Warn before the session exists: the dashboard pane prints the same
    // warning but immediately switches to the alternate screen.
    warn_if_broker_is_exposed(&broker_config, out);

    // And, as in `start`, the agent cap before any worktree is created.
    crate::surface::layout_for(mappings.len(), has_dashboard, &grid)?;

    let backend = TmuxBackend::new();
    // Broker: a dashboard surface and the broker URL in the session env.
    let mut plan = bare_plan(
        &session_name,
        mouse,
        config.border_affordances_enabled(),
        &broker_config,
        has_dashboard,
        repo_root,
        grid,
    );

    // Install the bundled packages at the repository root before any pane,
    // as the bare path does.
    crate::init::refresh_root_scripts(repo_root, config)?;
    warn_tracked_generated(repo_root, out);

    // Resolve the worktree package selection once: the same packages are
    // provisioned into each worktree and injected into its managed block.
    let worktree_inputs = crate::skills::WorktreeInputs {
        broker_enabled: broker_config.enabled,
        docs_base_url_configured: config.docs_base_url.is_some(),
        ..Default::default()
    };
    let worktree_packages = crate::skills::resolve_worktree_packages(worktree_inputs, repo_root)?;

    let mut worktree_entries = Vec::new();

    // Collect the distinct spec backends present in this session so
    // coordination renders embed the right `{{SPEC_PATH_DOCTRINE}}` if
    // they ever start referencing it. Today coordination.md does not,
    // but plumbing the value avoids a future drift.
    let session_backends: Vec<crate::specs::SpecBackendKind> = {
        let mut seen: Vec<crate::specs::SpecBackendKind> = Vec::new();
        for entry in spec_by_branch.values() {
            if !seen.contains(&entry.backend) {
                seen.push(entry.backend);
            }
        }
        seen
    };

    let worktree_runtime = config.worktree_runtime();

    // Approval flags resolve per worker (supervisor-config: resolved approval
    // flags apply on every worker-launch path, the spec-driven path
    // included): a worker profile's `approval`, else `agent_approval`, whose
    // default without a `[supervisor]` section is `"auto"`, exactly as `add`
    // does. Each `WorkerLaunch` already carries its level.
    let mut warnings = LaunchWarnings::default();
    let profiles = mappings
        .iter()
        .map(|(_, worker)| {
            worker
                .resolve_for_launch(&config.clis, repo_root)
                .map(|resolved| warnings.admit(resolved, out))
        })
        .collect::<Result<Vec<_>, _>>()?;

    for ((branch, worker), profile) in mappings.iter().zip(&profiles) {
        let cli = &worker.cli;
        let wt = git::create_worktree(repo_root, branch, !no_rebase, config.worktree_placement())?;
        if let Some(reason) = &wt.rebase_skipped {
            out.warn(&super::launch::rebase_skip_notice(branch, reason));
        }

        // Same seam as `start`: provision after create, before the pane is
        // built, taking the lowest slot no already-created peer holds.
        let slot = crate::worktree_provision::allocate_slot(&worktree_entries);
        let provisioned = crate::worktree_provision::provision_worktree(
            repo_root,
            &wt.path,
            branch,
            &worktree_runtime,
            slot,
        )?;
        for warning in &provisioned.warnings {
            out.warn(&format!("warning: {branch}: {warning}"));
        }
        if let Some(summary) = provisioned.hook_summary() {
            out.line(&format!("  {branch}: {summary}"));
        }

        // Same seam as `start` / `attach_agent`: provision the selected
        // packages into this worktree, rendered for this agent, and inject
        // the same packages' skill text.
        let broker_url = broker_config.url();
        let render_inputs = crate::skills::RenderInputs {
            branch,
            root: false,
            broker_url: &broker_url,
            project,
            gates: config
                .supervisor
                .as_ref()
                .map(|s| s.gate_commands())
                .unwrap_or_default(),
            backends: &session_backends,
            family: profile.family(),
        };
        crate::init::provision_worktree_helpers(&wt.path, &worktree_packages, &render_inputs)?;
        let rendered_skill =
            crate::skills::render_worktree_skills(&worktree_packages, &render_inputs);
        let role_skill = render_role_skill(worker, repo_root, &render_inputs)?;

        let spec_content = spec_by_branch
            .get(branch.as_str())
            .map(|s| s.prompt.clone());
        let owned_files = spec_by_branch
            .get(branch.as_str())
            .and_then(|s| s.owned_files.clone());

        let assignment = crate::agents::WorktreeAssignment {
            branch: branch.clone(),
            cli: cli.clone(),
            spec_content,
            owned_files,
            role_skill,
            skill_content: rendered_skill,
            skill_packages: worktree_packages.iter().map(|r| r.package).collect(),
            inter_agent_rules: None,
            ..Default::default()
        };
        crate::agents::setup_worktree_agents_md(repo_root, &wt.path, &assignment)?;

        if broker_config.enabled {
            let agent_id = BranchName::new(branch).agent_id().into_string();
            let strict_guard = config
                .supervisor
                .as_ref()
                .is_none_or(SupervisorConfig::strict_branch_guard);
            crate::agents::install_git_hooks(
                &wt.path,
                &broker_config.url(),
                &agent_id,
                branch,
                strict_guard,
            )?;
            // A fresh start has no verification in flight: a freeze marker
            // left by a crashed orchestrator would block the worker forever.
            crate::freeze::clear_for_fresh_launch(&wt.path);
        }

        plan.surfaces.push(SurfaceSpec {
            label: branch.clone(),
            owner: wt.path.clone(),
            launch_command: profile.launch_command(&worker.approval, LaunchSession::None),
            ..Default::default()
        });

        worktree_entries.push(WorktreeEntry {
            branch: branch.clone(),
            worktree_path: crate::domain::WorktreePath::new(wt.path),
            cli: cli.clone(),
            profile: worker.profile_str().map(str::to_string),
            branch_created: wt.branch_created,
            base_branch: created_branch_base(repo_root, wt.branch_created),
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: provisioned.runtime_slot,
            cli_session_id: None,
            conversation_started: None,
            spec_id: spec_by_branch
                .get(branch.as_str())
                .map(|entry| entry.id.clone()),
        });
    }

    // Every reserved-index fact for this launch — the logging offset, the
    // recorded `dashboard_pane`, the discovery-file offset and the per-agent
    // prompt targets — comes from this one layout record.
    let layout = SessionLayout::planned(SessionMode::Bare, broker_config.enabled, has_dashboard);

    // The per-session broker authority credential, minted before anything
    // is launched; the host gets it through the one-shot hand-off file and
    // the receipt saved below persists the same value.
    let authority = if broker_config.enabled {
        Some(session::mint_authority()?)
    } else {
        None
    };

    // Open the session, attach session logging (no-op unless `[logging]
    // enabled`; agent indices shift by 1 when a dashboard occupies pane 0),
    // and even the grid's columns.
    // The session record is named from the start time the receipt saves.
    let created_at = SystemTime::now();
    let record = crate::logging::SessionRecord::when_enabled(
        config.logging.as_ref(),
        repo_root,
        &session_name,
        created_at,
    );
    launch_session(&backend, &plan, &layout, record.as_ref(), out)?;

    // Bring the broker host up in its detached service surface, wait for it
    // to answer as this repository's broker, and register every agent with
    // it — before the receipt is saved, so a host that never answers fails the
    // launch with persisted session state untouched, and before any boot
    // prompt is injected.
    if broker_config.enabled {
        // A host that fails takes the half-launched session down with it: no
        // receipt names that session, so nothing else could stop it.
        if let Err(e) = start_broker_host(
            &backend,
            &session_name,
            repo_root,
            &broker_config,
            &session::broker_log_path(&session_name)?,
            authority.as_deref(),
        ) {
            let _ = backend.close_session(&session_name);
            return Err(e);
        }
        register_agents_with_host(&broker_config.url(), &worktree_entries, out);
    }

    // Save session state and write the per-repo discovery file BEFORE
    // gating/injecting — matching the supervisor path's order (save, then
    // gate). A stuck dialog fails the gate-and-submit step below with `?`,
    // but the session and worktrees it already created must still be
    // discoverable: `git paw stop`/`purge` need the saved session, and
    // `sweep.sh` needs the discovery file, so a user can clean up or re-run
    // without the next launch forking a parallel `paw-<project>-2` session.
    let mut state = Session {
        session_name: session_name.clone(),
        repo_path: repo_root.to_path_buf(),
        project_name: project.to_string(),
        created_at,
        status: SessionStatus::Active,
        worktrees: worktree_entries,
        broker_port: None,
        broker_bind: None,
        broker_log_path: None,
        mode: SessionMode::Bare,
        // The layout already answers `None` for a broker-less launch, so this
        // needs no broker guard of its own.
        dashboard_pane: layout.recorded_dashboard_pane(),
        layout: layout.recorded_pane_layout(),
        broker_authority: authority,
        grid: Some(grid),
        orchestrator_invocations: Vec::new(),
    };

    if broker_config.enabled {
        state.broker_port = Some(broker_config.url_port());
        state.broker_bind = Some(broker_config.bind.clone());
        state.broker_log_path = Some(session::broker_log_path(&state.session_name)?);
    }

    // The discovery file is written under the session lock, right after
    // the session file it is derived from.
    SessionStore::open()?.create(&state, |saved| {
        // Write the per-repo discovery file sweep.sh reads. Mirrors `start`:
        // coding agents start at pane 1 when the launch has a dashboard, else
        // at pane 0.
        write_repo_discovery_file(
            &saved.repo_path,
            &saved.session_name,
            &saved.worktrees,
            layout.first_agent_index(),
            out,
        );
    })?;
    write_launch_record(record.as_ref(), &state, out);

    // Inject and submit each agent's prompt: the broker boot block (when
    // enabled), the task prompt's prose naming its spec assignment, and the
    // worktree rule — byte-identical to what the supervisor path builds for
    // the same spec (`compose_launch_prompt`). Unlike the bare `start`
    // pre-fill (no human types a spec-driven task, so leaving it unsubmitted
    // would strand the agent), this submits via the same split-send +
    // settle-delay mechanism the supervisor path uses, and runs even when the
    // broker is disabled — the boot block is broker-specific and correctly
    // suppressed without one, but the agent's assignment is not.
    //
    // Gated on launch-readiness first, exactly as the supervisor path gates
    // each agent pane: this path now sends a real `Enter` (unlike the bare
    // pre-fill above), so a blind submit into a pane still showing an
    // unanswered first-run trust/bypass dialog could accidentally accept it.
    // A worker launched at `auto` that started in another mode gets no
    // prompt, and the session is stopped once every worker is checked.
    let mut pending_entry_points: Vec<PendingEntryPoint> = Vec::new();
    let mut mode_check = AutoModeCheck::new();
    for (idx, ((branch, worker), profile)) in mappings.iter().zip(&profiles).enumerate() {
        let pane_idx = layout.agent_index(idx);
        let cli_command = profile.launch_command(&worker.approval, LaunchSession::None);
        gate_pane_or_fail_on_dialog(
            &backend,
            &session_name,
            pane_idx,
            &worker.cli,
            &cli_command,
            &config.clis,
        )?;
        if !mode_check.check(
            &backend,
            &session_name,
            pane_idx,
            branch,
            worker,
            &config.clis,
            out,
        ) {
            continue;
        }
        let task_prompt = build_task_prompt(spec_by_branch.get(branch.as_str()).copied());
        let boot_block = broker_config.enabled.then(|| {
            crate::skills::build_boot_block(
                branch,
                &broker_config.url(),
                profile,
                worker.mcp_attached,
            )
        });
        let prompt = compose_launch_prompt(
            boot_block.as_deref(),
            Some(&task_prompt.prose),
            state.worktrees[idx].worktree_path.as_path(),
        );
        let delay = profile.submit_delay_ms();
        submit_prompt_to_pane(&backend, &session_name, pane_idx, &prompt, delay);
        if let Some(entry_point) = task_prompt.entry_point {
            pending_entry_points.push(PendingEntryPoint {
                pane_index: pane_idx,
                agent_id: BranchName::new(branch).agent_id().into_string(),
                entry_point,
                settle_delay_ms: delay,
                prompt_profile: profile.compiled_prompt_profile()?,
            });
        }
    }

    mode_check.finish_start(
        &backend,
        &SessionStore::open()?,
        repo_root,
        &session_name,
        out,
    )?;

    // Every prompt is out; now submit the workflow entry points declared by
    // the spec formats that have one, each once its own pane goes idle.
    submit_entry_points(&backend, &session_name, pending_entry_points, out);

    Ok(LaunchOutcome::Attach {
        session_name,
        resume: Vec::new(),
    })
}

/// Whether a surface's foreground `process` name is this git-paw binary.
fn runs_git_paw(process: &str) -> bool {
    let own = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.file_name().map(|n| n.to_string_lossy().into_owned()));
    process == "git-paw" || own.is_some_and(|name| name == process)
}

/// Brings an existing session back for a `git paw start` that found one:
/// restarts a paused session, recovers a stopped one, and leaves an active
/// one alone. The outcome tells the caller what to do with the terminal —
/// attach to the revived session, or reattach-or-refuse for one that was
/// already running. Every outcome carries the session's resume summary facts.
pub(crate) fn revive_existing(
    repo_root: &Path,
    existing: &Session,
    effective: &SessionStatus,
    out: &mut dyn Output,
) -> Result<LaunchOutcome, PawError> {
    match effective {
        SessionStatus::Paused => {
            out.line(&format!(
                "Restarting paused session '{}' (broker + reattach)...",
                existing.session_name
            ));
            warn_tracked_generated(repo_root, out);
            restart_from_pause_detached(repo_root, existing, out)?;
            // A pause keeps the agent panes, so every agent is still running.
            Ok(LaunchOutcome::Attach {
                session_name: existing.session_name.clone(),
                resume: resume_summary::probe_running_facts(repo_root, &existing.worktrees),
            })
        }
        SessionStatus::Active => Ok(LaunchOutcome::AlreadyRunning {
            session_name: existing.session_name.clone(),
            resume: resume_summary::probe_running_facts(repo_root, &existing.worktrees),
        }),
        SessionStatus::Stopped => {
            out.line(&format!(
                "Recovering session '{}'...",
                existing.session_name
            ));
            warn_tracked_generated(repo_root, out);
            let recovered = recover_session_detached(repo_root, existing, out)?;
            Ok(LaunchOutcome::Attach {
                session_name: recovered.session_name,
                resume: resume_summary::probe_resume_facts(
                    repo_root,
                    &existing.worktrees,
                    &recovered.resumes,
                ),
            })
        }
    }
}

/// Warns once, on stderr, about generated files tracked in the main
/// checkout's index: a launch rewrites them in every worktree, where an agent
/// can commit them. Prints nothing when none are tracked or git cannot be
/// asked, and never fails the launch.
pub(crate) fn warn_tracked_generated(repo_root: &Path, out: &mut dyn Output) {
    let Some(tracked) =
        crate::init::tracked_generated_files(&crate::command_runner::RealCommandRunner, repo_root)
            .filter(|t| !t.is_empty())
    else {
        return;
    };
    out.warn(&format!(
        "warning: {}
         {}",
        crate::init::tracked_generated_detail(&tracked),
        crate::init::tracked_generated_remedy(&tracked)
    ));
}

/// What `start` does with an existing (not stale) session it found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExistingSessionAction {
    /// Restart, recover or report it, as [`revive_existing`] does.
    Revive,
    /// It records no agents and is stopped: discard it and launch the
    /// selection fresh.
    Replace,
    /// It records no agents and is running: refuse, naming `git paw add`.
    Refuse,
}

/// Decides [`ExistingSessionAction`]. Launch-selection flags (`--branches`,
/// `--specs`, `--from-all-specs`) are never silently dropped on a session that
/// has no agents to revive; with agents, or without a selection, `start`
/// behaves as it always has.
pub(crate) fn existing_session_action(
    recorded_agents: usize,
    has_selection: bool,
    effective: &SessionStatus,
) -> ExistingSessionAction {
    if recorded_agents > 0 || !has_selection {
        return ExistingSessionAction::Revive;
    }
    match effective {
        SessionStatus::Stopped => ExistingSessionAction::Replace,
        SessionStatus::Active | SessionStatus::Paused => ExistingSessionAction::Refuse,
    }
}

/// The CLI hint ending the selection-ignored notice and the empty-session
/// refusal. MCP `start_session` has no `git paw add`, so it strips this.
pub(crate) const ADD_AGENTS_CLI_HINT: &str =
    " — add agents with `git paw add <branch>` or `git paw add --from-spec <name>`";

/// Prints the recovery notice when `existing` is stale — its receipt says
/// `active` but its tmux session is gone — and records agents, so `start`
/// is about to recover it rather than launch fresh.
pub(crate) fn warn_if_recovering_stale(existing: &Session, out: &mut dyn Output) {
    if existing.worktrees.is_empty() {
        return;
    }
    let liveness = tmux::session_liveness(existing.session_name.as_str());
    if session::DisplayStatus::from_receipt(&existing.status, liveness)
        != session::DisplayStatus::Stale
    {
        return;
    }
    let last_seen = existing
        .created_at_iso8601()
        .map(|t| format!(" (last seen {t})"))
        .unwrap_or_default();
    out.warn(&format!(
        "notice: session '{}' was active but its tmux session no longer exists{last_seen};\n        \
         recovering it on its existing worktrees",
        existing.session_name
    ));
}

/// The notice `start` prints when it revives, recovers or re-binds an
/// existing session although `--max-agents` was given: the session keeps the
/// grid it recorded at launch.
pub(crate) fn max_agents_ignored_notice(existing: &Session, flag: usize) -> String {
    format!(
        "notice: session '{}' already exists, so --max-agents {flag} was not applied; it keeps \
         the agent cap it was launched with ({})",
        existing.session_name,
        existing.grid_settings().max_agents
    )
}

/// The one-line notice `start` prints when it revives a session that has
/// agents and so does not apply the launch selection it was given.
pub(crate) fn selection_ignored_notice(session_name: &SessionName) -> String {
    format!(
        "notice: session '{session_name}' already has agents, so the launch selection was not \
         applied{ADD_AGENTS_CLI_HINT}"
    )
}

/// The one-line notice `start --unattended` prints when it drives a running
/// session that has no agents and so does not apply the launch selection.
pub(crate) fn empty_session_selection_notice(session_name: &SessionName) -> String {
    format!(
        "notice: session '{session_name}' is running with no agents, so the launch selection \
         was not applied{ADD_AGENTS_CLI_HINT}"
    )
}

/// What `git paw start` found for the repository's existing session.
#[derive(Debug)]
pub(crate) enum ExistingSession {
    /// No session: launch fresh.
    None,
    /// A dry run found a session. It is reported, never touched.
    DryRun(Session),
    /// A session to bring back, with its effective status.
    Resume {
        /// The session's receipt.
        session: Session,
        /// Its effective status (active, paused or stopped).
        effective: SessionStatus,
    },
}

/// The resume decision `start`, `start --from-specs` and the supervisor
/// launch share: finds the repository's session and, outside a dry run,
/// resolves its effective status. A stale session (receipt `active`, tmux
/// session gone) is `Stopped` to `effective_status`, so it is recovered on its
/// recorded worktrees.
///
/// # Errors
///
/// Returns an error when the session cannot be read.
pub(crate) fn existing_session_for_start(
    repo_root: &Path,
    dry_run: bool,
    out: &mut dyn Output,
) -> Result<ExistingSession, PawError> {
    let Some(existing) = session::find_session_for_repo(repo_root)? else {
        return Ok(ExistingSession::None);
    };
    if dry_run {
        return Ok(ExistingSession::DryRun(existing));
    }
    warn_if_recovering_stale(&existing, out);
    let effective = existing.effective_status(|name| session_has_live_agents(name, &existing));
    Ok(ExistingSession::Resume {
        session: existing,
        effective,
    })
}

/// Applies [`existing_session_action`] to `existing`. Returns the outcome when
/// the session was revived, `None` when it was discarded and the caller should
/// launch the selection fresh.
///
/// # Errors
///
/// Returns an error naming `git paw add` when a running session with no agents
/// is given a selection, or when reviving or discarding the session fails.
pub(crate) fn handle_existing_session(
    repo_root: &Path,
    existing: &Session,
    effective: &SessionStatus,
    has_selection: bool,
    max_agents: Option<usize>,
    out: &mut dyn Output,
) -> Result<Option<LaunchOutcome>, PawError> {
    match existing_session_action(existing.worktrees.len(), has_selection, effective) {
        ExistingSessionAction::Revive => {
            if has_selection {
                out.warn(&selection_ignored_notice(&existing.session_name));
            }
            if let Some(flag) = max_agents {
                out.warn(&max_agents_ignored_notice(existing, flag));
            }
            revive_existing(repo_root, existing, effective, out).map(Some)
        }
        ExistingSessionAction::Replace => {
            out.line(&format!(
                "Session '{}' had no agents; replacing it with the selection...",
                existing.session_name
            ));
            super::purge::discard_session(repo_root, existing, out)?;
            Ok(None)
        }
        ExistingSessionAction::Refuse => Err(PawError::SessionError(format!(
            "session '{}' is running with no agents{ADD_AGENTS_CLI_HINT}",
            existing.session_name
        ))),
    }
}

/// Recreates the dashboard surface at `dashboard_index` unless a git-paw
/// process labelled `dashboard` still runs there.
fn recreate_dashboard_if_gone(
    backend: TmuxBackend,
    existing: &Session,
    repo_root: &Path,
    dashboard_index: u32,
) -> Result<(), PawError> {
    let anchor = backend.surface_at(&existing.session_name, dashboard_index as usize);
    // The label alone is not enough: a pane whose dashboard quit keeps
    // its `dashboard` title while a shell runs in it. Only a pane still
    // running git-paw under that label counts.
    let dashboard_running = backend
        .label_of(&anchor)
        .is_some_and(|label| label.trim() == "dashboard")
        && backend
            .foreground_process(&anchor)
            .is_some_and(|process| runs_git_paw(&process));
    if !dashboard_running {
        // Anchor the new surface on the recorded dashboard position (the
        // first agent's, which still exists in the live session); it is
        // inserted before that surface, mirroring the original layout.
        // The surface's label matches the per-pane labelling scheme: its
        // role.
        backend.spawn_surface(
            &existing.session_name,
            &SurfaceSpec {
                label: "dashboard".to_string(),
                owner: repo_root.to_path_buf(),
                launch_command: dashboard_command(),
                ..Default::default()
            },
            &SurfacePlacement::Before(anchor),
        )?;
    }
    Ok(())
}

/// Restarts a paused session: recreates the broker host (and the dashboard
/// pane, only when none is running) and updates status to `Active`. Skips
/// worktree creation, CLI spawning, and boot-prompt injection — coding-agent
/// panes are already running and retain their in-memory conversation state.
///
/// Returns once the session is up; it never attaches the terminal. The caller
/// attaches (`git paw start`) or binds a drive loop to the revived session
/// (an unattended re-attach). Keeping the revive itself shared is the point —
/// a second revive path would be a second place for the pending-prompt submit
/// and the broker restart to drift.
///
/// # Errors
///
/// Returns an error when the dashboard pane cannot be recreated or the
/// session cannot be saved; on every such path the session stays recorded
/// `Paused`, so a retry restarts the broker rather than reattaching to a
/// session it believes is already active.
pub(crate) fn restart_from_pause_detached(
    repo_root: &Path,
    existing: &Session,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    tmux::ensure_tmux_installed()?;
    let backend = TmuxBackend::new();
    // The orchestrator that froze a branch did not survive the pause; a
    // marker left behind would block its worker and be restored as frozen.
    crate::freeze::clear_stale_freezes(
        existing.worktrees.iter().map(|w| w.worktree_path.as_path()),
    );

    let dashboard_index = SessionLayout::of(existing).dashboard_index_or_default();

    let mut updated = existing.clone();
    // Re-stamp the broker log path, so a session paused under a git-paw that
    // used a single shared `broker.log` resumes onto the per-session name
    // instead of leaving the old file behind for purge to miss.
    //
    // The host is handed this path on argv; it is saved here too so the
    // receipt names the file the host writes and purge deletes.
    //
    // `status` deliberately stays `Paused` for this write. Recording `Active`
    // here would mean a failure starting the host below left a session marked
    // active with tmux still alive, which the next `git paw start` would
    // reattach to instead of restarting the broker. The flip to `Active`
    // happens once the host answers.
    let store = SessionStore::open()?;
    if updated.broker_port.is_some() {
        let log_path = session::broker_log_path(&updated.session_name)?;
        updated.broker_log_path = Some(log_path.clone());
        store.update(&updated.session_name, |s| {
            s.broker_log_path = Some(log_path);
            Ok(())
        })?;
    }

    // Config is loaded BEST-EFFORT, once, for the three consumers below: the
    // broker-exposure warning, the pending-prompt submit delays, and the
    // discovery file's orchestrator entry. A resume recreates the dashboard
    // pane and re-spawns the broker, so a config that no longer parses must not
    // abort what follows — that would leave the session half-resumed, with no
    // saved state update and no discovery file. Every consumer has a sane
    // fallback (no warning, the built-in submit delay, no orchestrator entry),
    // so defaults are strictly better than an error here.
    // A resume helper: the command that called it shows the config's warnings.
    let config = config::load_config(repo_root, None).map_or_else(
        |e| {
            out.warn(&format!(
                "warning: could not load config while resuming '{}' ({e}); \
                 continuing with defaults for submit delays and the discovery file",
                updated.session_name
            ));
            PawConfig::default()
        },
        config::Loaded::discard_warnings,
    );

    // Recreate the broker host only when the original session had a broker
    // enabled. Without a broker there is no host and no dashboard to recreate;
    // pause+resume on a no-broker session is purely the detach/attach cycle.
    if let (Some(port), Some(bind), Some(log_path)) = (
        existing.broker_port,
        existing.broker_bind.as_ref(),
        updated.broker_log_path.as_ref(),
    ) {
        // The host binds the address the session's agents were handed, which
        // is the saved one, not necessarily the current config's.
        let recorded = config::BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: bind.clone(),
            ..config.broker.clone()
        };

        // Resuming re-spawns the broker, so the exposure warning belongs here
        // too — the host's own copy lands in its detached service surface.
        // It is judged on the address the host will bind: a session saved on
        // `0.0.0.0` resumes onto every interface even if the config has since
        // gone back to loopback.
        warn_if_broker_is_exposed(&recorded, out);
        start_broker_host(
            &backend,
            &existing.session_name,
            repo_root,
            &recorded,
            log_path,
            existing.broker_authority.as_deref(),
        )?;
        // A session saved before the authority credential existed has none:
        // the host just minted one and saved it into the receipt before
        // serving. Keep it, rather than writing the pre-host copy back below.
        if updated
            .broker_authority
            .as_deref()
            .is_none_or(str::is_empty)
        {
            updated.broker_authority =
                session::load_session_from(&existing.session_name, &session::sessions_dir()?)?
                    .and_then(|saved| saved.broker_authority);
        }

        // Pause leaves the dashboard running; it reconnects on its own once
        // the host answers. Only a session paused before the host split —
        // whose pause killed the dashboard pane, since that pane was the
        // broker — has none, and gets it recreated. A session that recorded
        // no dashboard never gains one, whatever the flag or config says now.
        if existing.has_dashboard() {
            recreate_dashboard_if_gone(backend, existing, repo_root, dashboard_index)?;
        }
    }

    // The dashboard pane is up (or there was never one to recreate), so the
    // session is genuinely running again. Every failure path above returned
    // early with the session still recorded `Paused`, which is what lets a
    // retry of `git paw start` restart the broker rather than reattach to a
    // session it believes is already active.
    updated.status = SessionStatus::Active;

    let held_before: Vec<String> = held_prompt_branches(&updated);
    submit_held_boot_prompts(&backend, &mut updated, &config, out);
    let still_held = held_prompt_branches(&updated);
    let submitted: Vec<String> = held_before
        .into_iter()
        .filter(|b| !still_held.contains(b))
        .collect();

    save_resumed(&backend, &store, repo_root, &updated, &submitted, out)
}

/// Records the resumed session `Active` (clearing the boot prompts this resume
/// submitted) and rewrites the per-repo discovery file, both under the
/// session lock.
fn save_resumed(
    backend: &dyn TerminalBackend,
    store: &SessionStore,
    repo_root: &Path,
    updated: &Session,
    submitted: &[String],
    out: &mut dyn Output,
) -> Result<(), PawError> {
    // Rewrite the per-repo discovery file `sweep.sh` reads. A resume does not
    // rebuild the layout: it splits a NEW dashboard pane into the live session
    // at whatever index tmux assigns, so every agent's pane index can shift
    // relative to what the original launch recorded. Read the live indices back
    // (`list-panes` with `pane_current_path`, matched to each worktree) rather
    // than assuming the launch-time offsets. They are read HERE, before the
    // session lock is taken: no tmux call runs under it.
    let live_positions: Vec<(std::path::PathBuf, usize)> = updated
        .worktrees
        .iter()
        .filter_map(|wt| {
            position_owned_by(backend, &updated.session_name, wt.worktree_path.as_path())
                .map(|idx| (wt.worktree_path.as_path().to_path_buf(), idx))
        })
        .collect();

    // Re-read under the lock and apply only this resume's changes, so a
    // worktree another process added or removed meanwhile is kept.
    store.update_then(
        &updated.session_name,
        |s| {
            s.status = SessionStatus::Active;
            for wt in &mut s.worktrees {
                if submitted.contains(&wt.branch) {
                    wt.pending_boot_prompt = None;
                    wt.pending_entry_point = None;
                    if wt.cli_session_id.is_some() {
                        wt.conversation_started = Some(true);
                    }
                }
            }
            Ok(())
        },
        |saved| {
            let offset = agent_pane_offset(saved);
            let agents = saved
                .worktrees
                .iter()
                .enumerate()
                .map(|(idx, wt)| session::RepoAgentEntry {
                    branch_id: BranchName::new(&wt.branch).agent_id().into_string(),
                    worktree_path: wt.worktree_path.as_path().to_path_buf(),
                    cli: wt.cli.clone(),
                    pane_index: live_positions
                        .iter()
                        .find(|(path, _)| wt.worktree_path == *path)
                        .map_or(offset + idx, |(_, pos)| *pos),
                })
                .collect();
            write_repo_discovery_file_with_agents(repo_root, &saved.session_name, agents, out);
        },
    )?;

    Ok(())
}

/// Branches of the worktrees still holding an unsubmitted boot prompt.
fn held_prompt_branches(session: &Session) -> Vec<String> {
    session
        .worktrees
        .iter()
        .filter(|w| w.pending_boot_prompt.is_some())
        .map(|w| w.branch.clone())
        .collect()
}

/// The layout position of the live surface `worktree` owns in `session`, read
/// through the terminal port and matched by the core owner rule
/// ([`resolve_agent`]: exact canonical-path equality). `None` when no live
/// surface is owned by it or the surfaces cannot be listed.
pub(crate) fn position_owned_by(
    backend: &dyn TerminalBackend,
    session: &SessionName,
    worktree: &Path,
) -> Option<usize> {
    let roster = [("", worktree)];
    backend
        .list_surfaces(session)
        .ok()?
        .into_iter()
        .find(|surface| {
            surface
                .owner
                .as_deref()
                .is_some_and(|owner| resolve_agent(owner, roster).is_some())
        })
        .map(|surface| surface.position)
}

/// Submit the boot prompts held for agents added while the session was paused
/// (design D4 of git-paw-add): they were registered with their pane created
/// but their prompt left unsubmitted, and a resume starts them alongside the
/// rest. Existing (pre-pause) agents carry no pending prompt and are left
/// untouched — they continue their in-flight conversations on reattach.
///
/// Each submit passes the launch-readiness gate first: this path sends a real
/// `Enter`, so a blind submit into a pane still showing an unanswered
/// first-run trust/bypass dialog could accidentally accept it. Unlike every
/// other gated path, a blocked pane does NOT fail the command — the rest of
/// the session has already restarted, so the pane KEEPS its held prompt for
/// the next restart (the `take` happens only once the gate passes) and is
/// reported on stderr instead. A pane whose worktree cannot be resolved to a
/// live pane is treated the same way — held and reported as "pane not found"
/// — rather than submitted at a computed index another agent may occupy.
///
/// A held **workflow entry point** is taken INSIDE the same arm that takes
/// its prompt, and queued against the same live pane index. That nesting is
/// what keeps the pair together: a prompt the gate blocks, or whose pane was
/// not found, never reaches the `take` of its entry point, so both stay held
/// for the next restart. The entry points are submitted once, after the
/// blocked report, under the idle rule every launch path applies
/// (`boot-block`, "A declared workflow entry point is submitted as its own
/// composer line").
///
/// Takes `&mut Session` because a submitted prompt is cleared from the
/// session the caller then saves; a blocked pane's prompt stays on it.
#[allow(clippy::too_many_lines)]
fn submit_held_boot_prompts(
    backend: &dyn TerminalBackend,
    updated: &mut Session,
    config: &PawConfig,
    out: &mut dyn Output,
) {
    if !updated
        .worktrees
        .iter()
        .any(|w| w.pending_boot_prompt.is_some())
    {
        return;
    }

    let session_name = updated.session_name.clone();
    let dashboard = updated.dashboard_pane;
    // The approval level a relaunch would need, resolved as the recovery path
    // resolves it: a session with no `[supervisor]` section falls back to the
    // default, exactly as `start` and `add` do.
    let default_sup = SupervisorConfig::default();
    let approval = config
        .supervisor
        .as_ref()
        .unwrap_or(&default_sup)
        .worker_approval();
    let mut blocked: Vec<String> = Vec::new();
    let mut pending_entry_points: Vec<PendingEntryPoint> = Vec::new();
    let mut warnings = LaunchWarnings::default();
    let repo_root = updated.repo_path.clone();
    let mut mode_check = AutoModeCheck::new();

    for wt in &mut updated.worktrees {
        if wt.pending_boot_prompt.is_none() {
            continue;
        }
        // Resolve the pane LIVE rather than from the launch-time offset: a
        // resume splits a new dashboard pane in at whatever index tmux
        // assigns, so a computed index can name a different agent's pane (the
        // same reason the discovery-file rewrite re-resolves). Fail closed: a
        // pane that cannot be resolved keeps its prompt held and is reported,
        // never typed into at a guessed index where another agent's ready CLI
        // would take the prompt and its Enter.
        let Some(pane_idx) = position_owned_by(backend, &session_name, wt.worktree_path.as_path())
        else {
            blocked.push(format!("  {}: pane not found", wt.branch));
            continue;
        };
        // The worker as recorded: its profile from the current config, else
        // its CLI (recovery reports a removed profile; this only types).
        let (worker, _) = crate::worker::WorkerLaunch::recorded(
            &wt.branch,
            &wt.cli,
            wt.profile.as_deref(),
            &config.profiles,
            approval,
        );
        let resolved = resolve_for_launch(&worker.cli, &config.clis, &worker.approval, &repo_root)
            .and_then(|resolved| {
                let profile = warnings.admit(
                    resolved.with_profile_args(worker.profile_args.as_deref()),
                    out,
                );
                Ok((profile.compiled_prompt_profile()?, profile))
            });
        let (prompt_profile, profile) = match resolved {
            Ok(resolved) => resolved,
            Err(e) => {
                blocked.push(format!("  {} (pane {pane_idx}): {e}", wt.branch));
                continue;
            }
        };
        let cli_command = profile.launch_command(&worker.approval, LaunchSession::None);

        match gate_pane_or_fail_on_dialog(
            backend,
            &session_name,
            pane_idx,
            &wt.cli,
            &cli_command,
            &config.clis,
        ) {
            // A worker at `auto` that is not in auto mode would wait on every
            // command, so its prompt stays held like a blocked pane's.
            Ok(())
                if !mode_check.check_cli(
                    backend,
                    &session_name,
                    pane_idx,
                    &wt.branch,
                    &profile,
                    worker.approval,
                    out,
                ) =>
            {
                blocked.push(format!(
                    "  {} (pane {pane_idx}): not in auto mode",
                    wt.branch
                ));
            }
            Ok(()) => {
                if let Some(pending) = wt.pending_boot_prompt.take() {
                    let delay = profile.submit_delay_ms();
                    submit_prompt_to_pane(backend, &session_name, pane_idx, &pending, delay);
                    // Taken INSIDE this arm, against the pane index already
                    // resolved above: a prompt the gate blocked, or whose
                    // pane was not found, never reaches here, so its entry
                    // point stays held with it.
                    if let Some(entry_point) = wt.pending_entry_point.take() {
                        // The resolved index should never be the dashboard,
                        // but refuse it if it is: the idle predicate cannot
                        // catch a mistargeted pane, because a dashboard pane
                        // has no input box and none of the prompt or
                        // mid-response markers, so it reads as idle.
                        if dashboard
                            .is_some_and(|d| usize::try_from(d).is_ok_and(|d| d == pane_idx))
                        {
                            out.warn(&format!(
                                "warning: '{}' resolved to the dashboard pane, so its workflow \
                                 command was not submitted; once the agent is idle, submit: \
                                 {entry_point}",
                                wt.branch
                            ));
                        } else {
                            pending_entry_points.push(PendingEntryPoint {
                                pane_index: pane_idx,
                                agent_id: BranchName::new(&wt.branch).agent_id().into_string(),
                                entry_point,
                                settle_delay_ms: delay,
                                prompt_profile: prompt_profile.clone(),
                            });
                        }
                    }
                }
            }
            Err(e) => blocked.push(format!("  {} (pane {pane_idx}): {e}", wt.branch)),
        }
    }

    if !blocked.is_empty() {
        out.warn(&format!(
            "warning: {} pane(s) were blocked on an unanswered first-run dialog, were \
             not in auto mode, or could not be found, so their held boot prompts were NOT submitted and stay held; \
             they are retried the next time the session is resumed from pause \
             (`git paw pause`, then `git paw start`):\n{}\n\
             The rest of the session has restarted.",
            blocked.len(),
            blocked.join("\n")
        ));
    }

    // The session already runs, so a worker in the wrong mode is reported,
    // not torn down: its prompt stays held until it runs in auto mode.
    if let Err(e) = mode_check.finish() {
        out.warn(&format!("warning: {e}"));
    }

    // After the blocked report, so a user reading stderr sees what was held
    // before the launch blocks waiting for the panes that were not.
    submit_entry_points(backend, &session_name, pending_entry_points, out);
}

#[cfg(test)]
mod tests {
    use super::{ExistingSessionAction, existing_session_action};
    use crate::session::SessionStatus;

    /// Scenario "`max_agents` on an existing session is reported as not
    /// applied": the notice names the flag's value and the recorded cap.
    #[test]
    fn a_max_agents_flag_on_an_existing_session_names_the_kept_cap() {
        let session = crate::session::Session {
            grid: Some(crate::surface::GridSettings {
                max_agents: 12,
                ..Default::default()
            }),
            ..crate::session::test_support::session()
        };
        let notice = super::max_agents_ignored_notice(&session, 30);
        assert!(
            notice.contains("--max-agents 30 was not applied"),
            "{notice}"
        );
        assert!(notice.contains("launched with (12)"), "{notice}");
    }

    /// tmux-orchestration "A live empty session refuses and names add" and
    /// "A selection given to a session with agents is reported as not
    /// applied": both messages point at `git paw add`.
    #[test]
    fn a_live_empty_session_with_a_selection_is_refused_naming_add() {
        let existing = crate::session::Session {
            worktrees: Vec::new(),
            ..crate::session::test_support::session()
        };
        let mut out = crate::commands::CaptureOutput::default();
        let err = super::handle_existing_session(
            std::path::Path::new("/nonexistent"),
            &existing,
            &SessionStatus::Active,
            true,
            None,
            &mut out,
        )
        .expect_err("a live empty session refuses a selection");
        assert!(err.to_string().contains("git paw add"), "{err}");
        let ignored = super::selection_ignored_notice(&existing.session_name);
        assert!(
            ignored.contains("the launch selection was not applied")
                && ignored.contains("git paw add <branch>"),
            "{ignored}"
        );
    }

    // tmux-orchestration / *start never ignores launch selection on a session
    // with no agents*: each scenario's decision.
    #[test]
    fn existing_session_action_table() {
        use ExistingSessionAction::{Refuse, Replace, Revive};
        let cases = [
            // (agents, selection, status, expected, scenario)
            (
                0,
                true,
                SessionStatus::Stopped,
                Replace,
                "stopped empty + selection",
            ),
            (
                0,
                true,
                SessionStatus::Active,
                Refuse,
                "live empty + selection",
            ),
            (
                0,
                true,
                SessionStatus::Paused,
                Refuse,
                "paused empty + selection",
            ),
            (
                0,
                false,
                SessionStatus::Stopped,
                Revive,
                "no selection keeps recover",
            ),
            (
                0,
                false,
                SessionStatus::Active,
                Revive,
                "no selection keeps reattach",
            ),
            (
                2,
                true,
                SessionStatus::Stopped,
                Revive,
                "agents keep recover",
            ),
            (
                2,
                true,
                SessionStatus::Active,
                Revive,
                "agents keep reattach",
            ),
        ];
        for (agents, selection, status, expected, scenario) in cases {
            assert_eq!(
                existing_session_action(agents, selection, &status),
                expected,
                "{scenario}"
            );
        }
    }

    /// A paused session holding `feat/b`'s boot prompt (and entry point) for
    /// the restart, with `feat/b`'s worktree at `worktree`.
    fn held_session(worktree: &std::path::Path) -> crate::session::Session {
        let mut session = crate::session::test_support::session();
        session.session_name = crate::domain::SessionName::from_recorded("paw-held".to_string());
        session.repo_path = std::path::PathBuf::from("/");
        session.worktrees = vec![crate::session::WorktreeEntry {
            branch: "feat/b".to_string(),
            worktree_path: crate::domain::WorktreePath::new(worktree.to_path_buf()),
            pending_boot_prompt: Some("do the task".to_string()),
            pending_entry_point: Some("/opsx:apply b".to_string()),
            ..crate::session::test_support::worktree_entry()
        }];
        session
    }

    fn typed_anything(fake: &crate::terminal::fake::FakeBackend) -> bool {
        fake.operations().iter().any(|op| {
            matches!(
                op,
                crate::terminal::fake::Operation::SendText { .. }
                    | crate::terminal::fake::Operation::SendKey { .. }
            )
        })
    }

    /// A restart does not submit a held prompt on top of a first-run dialog:
    /// it names the agent and its condition, and keeps the prompt for the
    /// next resume from pause.
    #[test]
    fn a_held_prompt_stays_held_over_a_first_run_dialog() {
        let worktree = tempfile::tempdir().unwrap();
        let mut session = held_session(worktree.path());
        let fake = crate::terminal::fake::FakeBackend::new();
        let surface = fake.add_surface("paw-held", 0, Some(worktree.path()));
        fake.script_screens(&surface, &[Some("Bypass Permissions mode\n")]);
        let mut out = crate::commands::CaptureOutput::default();

        super::submit_held_boot_prompts(
            &fake,
            &mut session,
            &crate::config::PawConfig::default(),
            &mut out,
        );

        assert!(!typed_anything(&fake), "{:?}", fake.operations());
        assert_eq!(
            session.worktrees[0].pending_boot_prompt.as_deref(),
            Some("do the task")
        );
        let warnings = out.warnings.join("\n");
        assert!(warnings.contains("acceptance dialog"), "{warnings}");
        assert!(warnings.contains("feat/b"), "{warnings}");
        assert!(
            warnings.contains("stay held") && warnings.contains("resumed from pause"),
            "{warnings}"
        );
    }

    /// A held agent whose pane is gone is reported, types into no other pane,
    /// and keeps both its prompt and its entry point held together.
    #[test]
    fn a_held_prompt_and_entry_point_stay_held_when_the_pane_is_gone() {
        let worktree = tempfile::tempdir().unwrap();
        let foreign = tempfile::tempdir().unwrap();
        let mut session = held_session(worktree.path());
        let fake = crate::terminal::fake::FakeBackend::new();
        fake.add_surface("paw-held", 0, Some(foreign.path()));
        let mut out = crate::commands::CaptureOutput::default();

        super::submit_held_boot_prompts(
            &fake,
            &mut session,
            &crate::config::PawConfig::default(),
            &mut out,
        );

        assert!(!typed_anything(&fake), "{:?}", fake.operations());
        assert_eq!(
            session.worktrees[0].pending_boot_prompt.as_deref(),
            Some("do the task")
        );
        assert_eq!(
            session.worktrees[0].pending_entry_point.as_deref(),
            Some("/opsx:apply b")
        );
        let warnings = out.warnings.join("\n");
        assert!(warnings.contains("pane not found"), "{warnings}");
    }

    /// A worker added to a paused session at `auto` gets its prompt only on
    /// restart; if it is then not in auto mode, the prompt stays held and the
    /// restart says why, so it never works in manual mode unattended.
    #[test]
    fn a_held_prompt_is_not_submitted_to_a_worker_not_in_auto_mode() {
        let worktree = tempfile::tempdir().unwrap();
        let mut session = crate::session::test_support::session();
        session.session_name = crate::domain::SessionName::from_recorded("paw-held".to_string());
        session.repo_path = std::path::PathBuf::from("/");
        session.worktrees = vec![crate::session::WorktreeEntry {
            branch: "feat/b".to_string(),
            worktree_path: crate::domain::WorktreePath::new(worktree.path().to_path_buf()),
            pending_boot_prompt: Some("do the task".to_string()),
            ..crate::session::test_support::worktree_entry()
        }];
        let fake = crate::terminal::fake::FakeBackend::new();
        let surface = fake.add_surface("paw-held", 0, Some(worktree.path()));
        fake.script_screens(&surface, &[Some("? for shortcuts\n  ⏸ manual mode on")]);
        let mut out = crate::commands::CaptureOutput::default();

        super::submit_held_boot_prompts(
            &fake,
            &mut session,
            &crate::config::PawConfig::default(),
            &mut out,
        );

        assert!(
            !fake.operations().iter().any(|op| matches!(
                op,
                crate::terminal::fake::Operation::SendText { .. }
                    | crate::terminal::fake::Operation::SendKey { .. }
            )),
            "{:?}",
            fake.operations()
        );
        assert_eq!(
            session.worktrees[0].pending_boot_prompt.as_deref(),
            Some("do the task")
        );
        assert!(
            out.warnings
                .iter()
                .any(|w| w.contains("'feat/b' started in manual mode")),
            "{:?}",
            out.warnings
        );
    }
}
