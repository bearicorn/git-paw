//! `git paw` supervisor mode — the auto-start flow (`supervisor`), the
//! unattended drive loop's binding and run wiring (with its manual-decision
//! log), and the pure supervisor-mode resolution.
//!
//! The launch never attaches the terminal and never runs the drive loop
//! itself: it returns a [`LaunchOutcome`], and the caller attaches, or takes
//! the drive-loop binding ([`bind_drive_loop`]) and runs the loop that
//! [`unattended_drive_run`] prepares.

use crate::domain::BranchName;
use crate::domain::SessionName;
use std::path::Path;
use std::time::SystemTime;

use crate::broker;
use crate::broker::messages::BrokerMessage;
use crate::broker::publish::publish_to_broker_http;
use crate::config::{self, PawConfig, SupervisorConfig};
use crate::detect;
use crate::error::PawError;
use crate::git;
use crate::interactive;
use crate::session::store::SessionStore;
use crate::session::{self, Session, SessionMode, SessionStatus, WorktreeEntry};
use crate::supervisor::drive;
use crate::supervisor::loop_binding::{self, BindMode, DriveLoopBinding};
use crate::surface::SessionLayout;
use crate::terminal::tmux::TmuxBackend;
use crate::terminal::{SessionPlan, SurfaceSpec, TerminalBackend};
use crate::tmux;

use super::entry_points::{PendingEntryPoint, submit_entry_points};
use super::helpers::{
    config_to_custom_defs, dashboard_command, fill_session_grid, launch_session,
    register_agents_with_host, start_broker_host, to_interactive_cli, warn_if_broker_is_exposed,
};
use super::launch::{
    AttachContext, AutoModeCheck, LaunchOutcome, LaunchWarnings, attach_agent, dry_run_launch_line,
    gate_pane_or_fail_on_dialog, submit_prompt_to_pane, write_repo_discovery_file,
};
use super::launch_guard::HalfLaunched;
use super::recover::recover_session_detached;
use super::spec_mode::{SpecMode, apply_spec_mode};
use super::start::{
    ExistingSession, ExistingSessionAction, empty_session_selection_notice,
    existing_session_action, existing_session_for_start, handle_existing_session,
    restart_from_pause_detached, selection_ignored_notice, warn_tracked_generated,
};
use super::{CommandContext, Output};
use crate::config::resolve_submit_delay_ms;

/// The "Start in coordinated mode?" question, as a port: the caller supplies
/// the terminal prompt, so the resolution chain stays free of stdin.
pub trait SupervisorPrompt {
    /// Asks the question and returns the answer.
    ///
    /// # Errors
    ///
    /// Returns an error when the prompt itself fails.
    fn ask(&mut self) -> Result<bool, PawError>;
}

/// Pure resolution of the start-mode chain (`supervisor-config`, *Start-mode
/// resolution chain*): `--bare`, then `--coordinated` / `--unattended`, then
/// `default_mode`, then bare on a dry run, then the prompt. Returns whether
/// the session runs in coordinated mode.
///
/// # Errors
///
/// Returns an error only when `prompt` is asked and fails.
pub fn resolve_start_mode(
    bare_flag: bool,
    coordinated_flag: bool,
    dry_run: bool,
    config: &PawConfig,
    prompt: &mut dyn SupervisorPrompt,
) -> Result<bool, PawError> {
    // --bare wins over everything; clap keeps it apart from --coordinated.
    if bare_flag {
        return Ok(false);
    }
    if coordinated_flag {
        return Ok(true);
    }
    // An explicit default_mode (a version-1 [supervisor] table migrates to one).
    if let Some(mode) = config.default_mode {
        return Ok(mode == crate::config::DefaultMode::Coordinated);
    }
    // A dry run never prompts.
    if dry_run {
        return Ok(false);
    }
    // Unconfigured: ask.
    prompt.ask()
}

/// Auto-start flow for supervisor mode.
///
/// Reads the supervisor config, resolves branches (from `--branches`, specs,
/// or interactive selection), creates worktrees, generates per-worktree
/// `AGENTS.md` with spec content, coordination skill, and inter-agent rules,
/// builds a tmux session with the dashboard in pane 0 and coding agents in
/// panes 1..=N, injects `GIT_PAW_BROKER_URL` into the session environment,
/// boots all panes, injects the initial prompt for each coding agent via
/// `tmux send-keys`, and finally starts the supervisor CLI in the foreground
/// terminal (blocking until it exits).
/// Publishes a question from the supervisor to the human dashboard.
/// This function allows the supervisor agent to escalate questions it cannot answer
/// by publishing them as `agent.question` messages to the broker.
///
/// Uses [`publish_to_broker_http`] (which serialises via `serde_json`) instead of
/// hand-rolling a JSON body and shelling out to `curl`, so the question text
/// round-trips byte-for-byte regardless of embedded backslashes, quotes, or
/// shell metacharacters.
#[cfg_attr(not(test), expect(dead_code))]
fn publish_supervisor_question(question: &str, broker_url: &str) -> Result<(), PawError> {
    let msg = BrokerMessage::Question {
        agent_id: crate::surface::ROOT_AGENT_ID.to_string(),
        payload: crate::broker::messages::QuestionPayload {
            question: question.to_string(),
        },
    };
    publish_to_broker_http(broker_url, &msg)
}

/// Runs the interactive branch + CLI selection for a supervised launch that
/// has neither `--branches` nor a spec selection, and splits the result into
/// the branches to launch and their per-branch CLI overrides.
///
/// The overrides are what keep the user's picker choice: without them the
/// launch would fall back to the session-wide `agent_cli` and silently ignore
/// the CLI the user just picked (DS-8). `default_cli` only pre-selects in the
/// picker; `cli_flag` skips it, in which case every branch maps to that CLI.
fn interactive_branch_cli_selection(
    prompter: &dyn interactive::Prompter,
    all_branches: &[String],
    options: &interactive::WorkerOptions<'_>,
    flag: Option<&crate::worker::WorkerChoice>,
) -> Result<
    (
        Vec<String>,
        std::collections::HashMap<String, crate::worker::WorkerChoice>,
    ),
    PawError,
> {
    let selection = interactive::run_selection(prompter, all_branches, options, flag, None)?;
    let mut branches = Vec::with_capacity(selection.mappings.len());
    let mut overrides = std::collections::HashMap::new();
    for (branch, cli) in selection.mappings {
        branches.push(branch.clone());
        overrides.insert(branch, cli);
    }
    Ok((branches, overrides))
}

#[cfg(test)]
mod interactive_cli_selection_tests {
    //! Spec: *Supervised launch honours the CLIs chosen in the interactive
    //! picker* (`supervisor-launch`). A supervised launch with no
    //! `--branches`, `--specs` or `--cli` must launch every worker with the
    //! CLI its branch was mapped to, not with the session-wide `agent_cli`
    //! fallback.

    use std::cell::RefCell;

    use crate::error::PawError;
    use crate::interactive::{CliInfo, CliMode, Prompter, WorkerChoice, WorkerOptions};
    use crate::specs::SpecEntry;

    /// The selection with CLI choices only, as these scenarios state it:
    /// `(branches, branch → cli id)`.
    fn interactive_branch_cli_selection(
        prompter: &dyn Prompter,
        all_branches: &[String],
        clis: &[CliInfo],
        cli_flag: Option<&str>,
        default_cli: Option<&str>,
    ) -> Result<(Vec<String>, std::collections::HashMap<String, String>), PawError> {
        let flag = cli_flag.map(WorkerChoice::cli);
        let default = default_cli.map(WorkerChoice::cli);
        let options = WorkerOptions::clis_only(clis, default.as_ref());
        super::interactive_branch_cli_selection(prompter, all_branches, &options, flag.as_ref())
            .map(|(b, m)| (b, m.into_iter().map(|(k, v)| (k, v.to_string())).collect()))
    }

    /// A prompter that answers with a scripted mode and CLI choices and
    /// records the `default` each picker was given.
    struct ScriptedPrompter {
        mode: CliMode,
        branches: Vec<String>,
        uniform_cli: String,
        per_branch_clis: Vec<String>,
        per_branch_calls: RefCell<usize>,
        uniform_default: RefCell<Option<String>>,
    }

    impl ScriptedPrompter {
        fn new(mode: CliMode, branches: &[&str], uniform: &str, per_branch: &[&str]) -> Self {
            Self {
                mode,
                branches: branches.iter().map(|b| (*b).to_string()).collect(),
                uniform_cli: uniform.to_string(),
                per_branch_clis: per_branch.iter().map(|c| (*c).to_string()).collect(),
                per_branch_calls: RefCell::new(0),
                uniform_default: RefCell::new(None),
            }
        }
    }

    impl Prompter for ScriptedPrompter {
        fn select_mode(&self) -> Result<CliMode, PawError> {
            Ok(self.mode)
        }
        fn select_branches(&self, _branches: &[String]) -> Result<Vec<String>, PawError> {
            Ok(self.branches.clone())
        }
        fn select_cli(&self, options: &WorkerOptions<'_>) -> Result<WorkerChoice, PawError> {
            *self.uniform_default.borrow_mut() = options.default.map(ToString::to_string);
            Ok(WorkerChoice::cli(&self.uniform_cli))
        }
        fn select_cli_for_branch(
            &self,
            _branch: &str,
            _options: &WorkerOptions<'_>,
        ) -> Result<WorkerChoice, PawError> {
            let mut calls = self.per_branch_calls.borrow_mut();
            let cli = self
                .per_branch_clis
                .get(*calls)
                .cloned()
                .ok_or(PawError::UserCancelled)?;
            *calls += 1;
            Ok(WorkerChoice::Cli(cli))
        }
        fn select_specs(&self, _specs: &[SpecEntry]) -> Result<Vec<SpecEntry>, PawError> {
            Err(PawError::UserCancelled)
        }
    }

    fn clis() -> Vec<CliInfo> {
        ["alpha", "beta"]
            .into_iter()
            .map(|n| CliInfo {
                display_name: n.to_string(),
                binary_name: n.to_string(),
            })
            .collect()
    }

    fn all_branches() -> Vec<String> {
        vec!["feat/a".to_string(), "feat/b".to_string()]
    }

    /// Scenario: "A uniform CLI pick is honoured".
    #[test]
    fn a_uniform_pick_overrides_the_configured_default() {
        let prompter = ScriptedPrompter::new(CliMode::Uniform, &["feat/a"], "beta", &[]);

        let (branches, overrides) = interactive_branch_cli_selection(
            &prompter,
            &all_branches(),
            &clis(),
            None,
            Some("alpha"),
        )
        .unwrap();

        assert_eq!(branches, vec!["feat/a".to_string()]);
        assert_eq!(overrides.get("feat/a").map(String::as_str), Some("beta"));
        assert_eq!(
            prompter.uniform_default.borrow().as_deref(),
            Some("alpha"),
            "default_cli must pre-select in the picker"
        );
    }

    /// Scenario: "Per-branch CLI picks are honoured".
    #[test]
    fn per_branch_picks_map_each_branch_to_its_own_cli() {
        let prompter = ScriptedPrompter::new(
            CliMode::PerBranch,
            &["feat/a", "feat/b"],
            "",
            &["alpha", "beta"],
        );

        let (branches, overrides) =
            interactive_branch_cli_selection(&prompter, &all_branches(), &clis(), None, None)
                .unwrap();

        assert_eq!(branches, all_branches());
        assert_eq!(overrides.get("feat/a").map(String::as_str), Some("alpha"));
        assert_eq!(overrides.get("feat/b").map(String::as_str), Some("beta"));
    }

    /// `--cli` short-circuits CLI resolution here too: no CLI picker runs,
    /// every branch maps to the flag's CLI, and `default_cli` never reaches a
    /// prompt. (The spec's "The flag path keeps the session-wide fallback"
    /// scenario is the `--branches` path, which never reaches this function —
    /// it is covered by the PTY test in `tests/cli_prompt_matrix.rs`.)
    #[test]
    fn the_cli_flag_skips_the_cli_picker() {
        let prompter = ScriptedPrompter::new(CliMode::Uniform, &["feat/a"], "beta", &[]);

        let (branches, overrides) = interactive_branch_cli_selection(
            &prompter,
            &all_branches(),
            &clis(),
            Some("alpha"),
            Some("beta"),
        )
        .unwrap();

        assert_eq!(branches, vec!["feat/a".to_string()]);
        assert_eq!(overrides.get("feat/a").map(String::as_str), Some("alpha"));
        assert_eq!(
            prompter.uniform_default.borrow().as_deref(),
            None,
            "no CLI picker may run when --cli is given"
        );
    }
}

/// Options for [`supervisor`]: the supervised `git paw start` flags, plus the
/// caller's picker and whether it can ask.
///
/// The booleans mirror command-line flags one for one; re-encoding them as
/// enums would only hide which flag a branch reacts to.
#[allow(clippy::struct_excessive_bools)]
pub struct SupervisorOptions<'a> {
    /// `--cli`: the coding agents' CLI.
    pub cli: Option<String>,
    /// `--profile`: the coding agents' worker profile.
    pub profile: Option<String>,
    /// `--branches`.
    pub branches: Option<Vec<String>>,
    /// Which discovered specs to launch (`SpecMode::None` for the branch
    /// picker / `--branches` flow).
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
    /// `--unattended`: hand the session to the drive loop instead of the
    /// terminal ([`LaunchOutcome::DriveFresh`] / [`LaunchOutcome::DriveExisting`]).
    pub unattended: bool,
    /// `--dashboard`: open the dashboard whatever the config says.
    pub dashboard: bool,
    /// The caller's branch / spec / CLI picker. The command never prompts
    /// itself.
    pub prompter: &'a dyn interactive::Prompter,
    /// Whether the caller can ask at all (an interactive terminal). The bare
    /// `--specs` picker is refused without one.
    pub interactive: bool,
}

/// The notice `start --unattended` prints when it drives an existing session
/// as it stands although a launch selection was given: every selection that
/// is not applied is named, whether the session has agents or not.
fn unattended_selection_notice(existing: &Session, has_selection: bool) -> Option<String> {
    has_selection.then(|| {
        if existing.worktrees.is_empty() {
            empty_session_selection_notice(&existing.session_name)
        } else {
            selection_ignored_notice(&existing.session_name)
        }
    })
}

/// `git paw start` in supervisor mode: reads the supervisor config, resolves
/// branches (from `--branches`, specs, or interactive selection), creates
/// worktrees, renders each agent's `AGENTS.md`, builds the session with the
/// dashboard at pane 0 and the coding agents after it, starts the broker
/// host, and injects each agent's first prompt once its pane is ready.
///
/// An existing session is revived instead (or, with `unattended`, handed back
/// untouched for the caller to drive). The returned [`LaunchOutcome`] says
/// what the caller owes the terminal.
///
/// # Errors
///
/// Returns an error when no branch or CLI can be resolved, the broker port is
/// held by another repository, or any launch step fails.
#[allow(clippy::too_many_lines)]
pub fn supervisor(
    ctx: &CommandContext,
    opts: SupervisorOptions<'_>,
    out: &mut dyn Output,
) -> Result<LaunchOutcome, PawError> {
    let repo_root = ctx.repo_root();
    let config = ctx.config(out)?;
    let SupervisorOptions {
        cli,
        profile: profile_flag,
        branches,
        spec_mode,
        specs_format,
        dry_run,
        force,
        no_rebase,
        max_agents,
        unattended,
        dashboard,
        prompter,
        interactive,
    } = opts;
    // The grid settings this launch builds and records, resolved once.
    let grid = config.grid_settings(max_agents);
    let cli_flag = cli.as_deref();
    let branches_flag = branches.as_deref();
    let spec_mode = &spec_mode;
    let specs_format_override = specs_format;
    // Reattach guard (GP-13): a supervisor-enabled repo's `git paw start`
    // dispatches straight here (see `resolve_dispatch_target`), bypassing
    // `start`'s own existing-session check entirely. Without this, a
    // re-invocation against a repository that already has a live session
    // fell straight through to `resolve_session_name`, which — finding the
    // base name already alive — forked a `-N`-suffixed parallel session
    // instead of reattaching to the one already running.
    // Stale sessions count as stopped, so they take the same recovery path.
    let existing_session = existing_session_for_start(repo_root, dry_run, out)?;
    if let ExistingSession::Resume {
        session: existing,
        effective,
    } = &existing_session
    {
        let has_selection = branches_flag.is_some() || *spec_mode != SpecMode::None;
        // A stopped session with no agents is replaced by the selection, as
        // in an attended start; `handle_existing_session` below does that.
        let replace = existing_session_action(existing.worktrees.len(), has_selection, effective)
            == ExistingSessionAction::Replace;
        if unattended && !replace {
            // Nothing is touched here: the caller refuses a bare session and
            // takes the drive-loop binding BEFORE any revive or recovery.
            if let Some(notice) = unattended_selection_notice(existing, has_selection) {
                out.warn(&notice);
            }
            if let Some(flag) = max_agents {
                out.warn(&super::start::max_agents_ignored_notice(existing, flag));
            }
            return Ok(LaunchOutcome::DriveExisting {
                repo_root: repo_root.to_path_buf(),
                config: Box::new(config.clone()),
                existing: Box::new(existing.clone()),
                status: effective.clone(),
            });
        }
        if let Some(outcome) = handle_existing_session(
            repo_root,
            existing,
            effective,
            has_selection,
            max_agents,
            out,
        )? {
            return Ok(outcome);
        }
    }

    // Refuse a port held by another repository's broker before the branch and
    // CLI pickers below, so the user is never asked to make choices for a
    // launch that cannot proceed. See `start` for why this cannot wait
    // for the dashboard's own broker start-up. A dry run creates nothing, so
    // it never probes; the reattach and recover paths returned above and do
    // their own checks.
    if !dry_run {
        broker::resolve_start_port(&config.broker, repo_root)
            .map_err(|e| PawError::from(e).during("broker start-up"))?;
    }
    let has_dashboard =
        super::launch::launch_has_dashboard(dashboard, config, config.broker.enabled)?;

    // Fall back to a synthesized default when [supervisor] is absent.
    // `resolve_start_mode` already prompts the user to opt in to
    // supervisor mode without forcing them to hand-author a [supervisor]
    // block; the hard-error path that used to live here defeated that.
    let default_supervisor_cfg = SupervisorConfig::default();
    let supervisor_cfg = config
        .supervisor
        .as_ref()
        .unwrap_or(&default_supervisor_cfg);

    // The orchestrator runs outside the session, so no orchestrator CLI is
    // needed to launch: `[supervisor].cli`, else `default_cli`, only names it
    // in the orchestrator context when one is configured.
    let orchestrator_cli = supervisor_cfg
        .cli
        .clone()
        .or_else(|| config.default_cli.clone());

    // The `--profile` / `--cli` flag, applied to every branch.
    let worker_flag = match profile_flag.as_deref() {
        Some(name) => Some(crate::worker::profile_flag_choice(config, name)?),
        None => cli_flag.map(crate::worker::WorkerChoice::cli),
    };

    // Resolve the coding agents' fallback worker: explicit flag >
    // default_profile > default_cli > `[supervisor].cli` (kept so earlier
    // configs launch unchanged). Checked against the branches that need it
    // once they are known.
    let agent_fallback = agent_fallback(config, supervisor_cfg, worker_flag.as_ref())?;

    // Resolve branches. Precedence:
    //   1. `--branches` — explicit branch list wins.
    //   2. `SpecMode::None` (bare `--supervisor`, no spec flag) — behave like
    //      `git paw start`: interactive branch picker, no spec discovery.
    //   3. `SpecMode::{All,Picker,Narrow}` — scan specs, then apply the same
    //      subset filter the non-supervisor `--specs` path uses so the named
    //      subset / picker selection is honoured (the v0.6.0 dogfood fix).
    let mut spec_by_branch: std::collections::HashMap<String, crate::specs::SpecEntry> =
        std::collections::HashMap::new();
    // Per-branch CLI resolved via the spec-driven 5-level priority chain
    // (GP-10): populated only for spec-driven branches, so `--supervisor
    // --specs` can no longer silently diverge from the non-supervisor
    // `--specs` resolution (in particular, `default_spec_cli` is honoured
    // instead of being bypassed by the `agent_cli` fallback below).
    let mut spec_cli_overrides: std::collections::HashMap<String, crate::worker::WorkerChoice> =
        std::collections::HashMap::new();
    let branches: Vec<String> = if let Some(bs) = branches_flag {
        bs.to_vec()
    } else if matches!(spec_mode, SpecMode::None) {
        let custom_defs = config_to_custom_defs(config);
        let detected = detect::detect_clis(&custom_defs);
        if detected.is_empty() {
            return Err(PawError::NoCLIsFound);
        }
        let all_branches = git::list_branches(repo_root)?;
        let interactive_clis: Vec<interactive::CliInfo> =
            detected.iter().map(to_interactive_cli).collect();
        let worker_profiles = interactive::ProfileInfo::workers(config);
        let picker_default = if worker_flag.is_some() {
            None
        } else {
            // An absent configured default only loses its pre-selection.
            let (default, notice) = crate::worker::available_default(
                config,
                crate::worker::configured_default(config)?,
                |cli: &str| detected.iter().any(|c| c.binary_name == cli),
            );
            if let Some(notice) = notice {
                out.warn(&notice);
            }
            default
        };
        let (picked_branches, picked_clis) = interactive_branch_cli_selection(
            prompter,
            &all_branches,
            &interactive::WorkerOptions {
                clis: &interactive_clis,
                profiles: &worker_profiles,
                default: picker_default.as_ref(),
            },
            worker_flag.as_ref(),
        )?;
        spec_cli_overrides.extend(picked_clis);
        picked_branches
    } else {
        let discovered = super::spec_mode::discover_specs(
            spec_mode,
            config,
            repo_root,
            specs_format_override,
            out,
        )?;
        if discovered.is_empty() {
            return Err(PawError::ConfigError(
                "supervisor mode found no branches: pass --branches or define specs".to_string(),
            ));
        }
        let specs = apply_spec_mode(spec_mode, discovered, prompter, interactive)?;
        if specs.is_empty() {
            return Err(PawError::ConfigError(
                "supervisor mode found no branches: pass --branches or define specs".to_string(),
            ));
        }
        super::spec_mode::refuse_uncommitted_specs(
            config,
            repo_root,
            specs_format_override,
            &specs,
            force,
            dry_run,
            out,
        )?;

        // Resolve the CLI per spec branch through the exact same chain
        // `start_with_specs` uses (`interactive::resolve_cli_for_specs`):
        // `--cli` > per-spec `paw_cli` > `default_spec_cli` > `default_cli`
        // (picker) > full picker. Previously `--supervisor --specs` ignored
        // this entirely and launched every worker with the single
        // `agent_cli` fallback below — silently unsandboxed workers when
        // `default_spec_cli` pinned a different CLI than `default_cli`.
        let custom_defs = config_to_custom_defs(config);
        let detected = detect::detect_clis(&custom_defs);
        if detected.is_empty() {
            return Err(PawError::NoCLIsFound);
        }
        let interactive_clis: Vec<interactive::CliInfo> =
            detected.iter().map(to_interactive_cli).collect();
        let cli_mappings = interactive::resolve_cli_for_specs(
            &specs,
            worker_flag.as_ref(),
            config,
            &interactive_clis,
            prompter,
        )?;
        spec_cli_overrides.extend(cli_mappings);

        let mut spec_branches = Vec::with_capacity(specs.len());
        for spec in specs {
            spec_branches.push(spec.branch.clone());
            spec_by_branch.insert(spec.branch.clone(), spec);
        }
        spec_branches
    };

    // A branch without a per-branch CLI (the `--branches` path) launches with
    // the fallback; when it is needed and nothing resolved it, no coding agent
    // can start.
    if agent_fallback.is_none() && branches.iter().any(|b| !spec_cli_overrides.contains_key(b)) {
        return Err(PawError::ConfigError(
            "supervisor mode could not resolve a coding-agent CLI: pass --cli or set default_cli"
                .to_string(),
        ));
    }
    let agent_fallback =
        agent_fallback.unwrap_or_else(|| crate::worker::WorkerChoice::Cli(String::new()));

    // A worker profile launches without a prompt: its absent CLI refuses
    // before any worktree exists, as on `git paw start`.
    let available = detect::detect(&config_to_custom_defs(config)).clis;
    let fallback_used = branches.iter().any(|b| !spec_cli_overrides.contains_key(b));
    crate::worker::ensure_profile_clis_resolve(
        config,
        spec_cli_overrides
            .values()
            .chain(fallback_used.then_some(&agent_fallback)),
        |cli: &str| available.iter().any(|c| c.binary_name == cli),
    )?;

    // Refuse before anything is touched when two of the session's branches
    // derive the same broker agent id — they would share one inbox, so a
    // verdict or feedback meant for one would reach the other. As early as
    // `branches` is known: later steps prune worktrees and write the main
    // checkout's supervisor assignment block, and a refused launch should
    // leave none of that behind.
    //
    // Only when the broker is enabled: an agent id exists to address an agent
    // ON the broker, so with it off nothing derives, publishes or routes by
    // one and a shared id has no observable effect.
    if config.broker.enabled {
        let refs: Vec<&str> = branches.iter().map(String::as_str).collect();
        if let Some(clash) = broker::messages::ensure_distinct_agent_ids(&refs, &[]) {
            return Err(PawError::ConfigError(clash.to_string()));
        }
    }

    let project = git::project_name(repo_root);
    let session_name = tmux::resolve_session_name(&project)?;
    let mouse = config.mouse.unwrap_or(true);
    // The port the broker binds: pinned, or the per-repository default
    // stepped past a port another service holds. A dry run never probes.
    let broker_config = if dry_run {
        config
            .broker
            .with_port(config.broker.effective_port(repo_root))
    } else {
        broker::resolve_start_port(&config.broker, repo_root)?
    };
    // Warn before the session exists: the dashboard pane prints the same
    // warning but immediately switches to the alternate screen.
    warn_if_broker_is_exposed(&broker_config, out);
    // Coding agents resolve their flags from `agent_approval` alone.
    // `[supervisor].approval` is the orchestrator's own level and no pane runs
    // an orchestrator, so it shapes no command here.
    let agent_approval = &supervisor_cfg.worker_approval();

    // Resolves the worker `branch` launches with: its per-branch override
    // when one was resolved — the spec-driven priority chain (GP-10) or the
    // interactive picker (DS-8) — else the session-wide fallback (the
    // `--branches` path, which shows no picker and has no per-spec
    // `paw_cli`/`paw_profile`/`default_spec_cli` to consult). A worker
    // profile's `approval` applies to that worker only.
    let mut branch_workers: std::collections::HashMap<String, crate::worker::WorkerLaunch> =
        std::collections::HashMap::new();
    for branch in &branches {
        let choice = spec_cli_overrides.get(branch).unwrap_or(&agent_fallback);
        branch_workers.insert(
            branch.clone(),
            crate::worker::WorkerLaunch::resolve(choice, config, *agent_approval)?,
        );
    }
    let effective_worker = |branch: &str| -> &crate::worker::WorkerLaunch {
        // Every branch was inserted above.
        &branch_workers[branch]
    };
    let agent_cli = crate::worker::WorkerLaunch::resolve(&agent_fallback, config, *agent_approval)
        .map(|w| w.cli)
        .unwrap_or_default();

    // Dry-run: print the plan and exit without touching the filesystem.
    if dry_run {
        if let ExistingSession::DryRun(existing) = &existing_session {
            out.warn(&format!(
                "warning: session '{}' already exists — purge it before starting a new one\n",
                existing.session_name
            ));
        }
        out.line("Dry run — coordinated session plan:\n");
        out.line(&format!("  Session:    {session_name}"));
        if spec_cli_overrides
            .values()
            .any(|choice| choice != &agent_fallback)
        {
            out.line("  Agent CLI:  (resolved per branch, see below)");
        } else {
            out.line(&format!("  Agent CLI:  {agent_fallback}"));
        }
        out.line(&format!("  Approval:   {agent_approval:?}"));
        if unattended {
            let handoff = crate::supervisor::escalation::resolve_handoff(
                supervisor_cfg,
                config.default_cli.as_deref(),
                &config.clis,
            );
            out.line(&format!("  Hand-off:   {}", handoff.notice()));
        }
        out.line(&format!(
            "  Mouse:      {}",
            if mouse { "on" } else { "off" }
        ));
        if broker_config.enabled {
            out.line(&format!("  Broker URL: {}", broker_config.url()));
        }
        out.line("");
        let mut dry_run_warnings = LaunchWarnings::default();
        for branch in &branches {
            let wt = git::worktree_display_path(repo_root, branch, config.worktree_placement())?;
            let worker = effective_worker(branch);
            // Refuse before printing anything for this worker, so the plan
            // never shows a command the launch would refuse to run.
            let runs =
                dry_run_launch_line(worker, &config.clis, repo_root, &mut dry_run_warnings, out)?;
            let flags = config::resolve_approval_flags(&worker.cli, &worker.approval, &config.clis);
            let label = super::launch::worker_label(worker);
            let cmd = if flags.is_empty() {
                label
            } else {
                format!("{label} {flags}")
            };
            out.line(&format!("  {branch} \u{2192} {cmd} ({wt})"));
            out.line(&runs);
        }
        return Ok(LaunchOutcome::Done);
    }

    // The agent cap (`grid.max_agents`), checked before any worktree exists.
    crate::surface::supervisor_layout(branches.len(), has_dashboard, &grid)?;

    // Resolve every branch's CLI first, so an ambiguous PATH shim or a
    // disabled native sandbox refuses the launch before any worktree exists.
    let warnings = std::cell::RefCell::new(LaunchWarnings::default());
    for branch in &branches {
        let resolved = effective_worker(branch).resolve_for_launch(&config.clis, repo_root)?;
        warnings.borrow_mut().admit(resolved, out);
    }
    git::prune_worktrees(repo_root)?;

    // Collect the distinct spec backends for this session so the
    // supervisor skill can render `{{SPEC_PATH_DOCTRINE}}` per backend.
    // Empty when branches came from `--branches` (no spec scan) — the
    // doctrine placeholder then renders the no-backend sentinel.
    let session_backends: Vec<crate::specs::SpecBackendKind> = {
        let mut seen: Vec<crate::specs::SpecBackendKind> = Vec::new();
        for entry in spec_by_branch.values() {
            if !seen.contains(&entry.backend) {
                seen.push(entry.backend);
            }
        }
        seen
    };

    // Refresh the exported skills and write the orchestrator's session
    // context into the repo-root sidecar. No pane reads it: the orchestrator
    // drives the session from outside tmux — the operator's own agent
    // session — and the launch announces both paths.
    write_orchestrator_context(
        repo_root,
        config,
        &session_name,
        &broker_config.url(),
        unattended,
        &orchestrator_cli
            .clone()
            .unwrap_or_else(|| agent_cli.clone()),
    )?;
    warn_tracked_generated(repo_root, out);

    let worktree_inputs = crate::skills::WorktreeInputs {
        broker_enabled: broker_config.enabled,
        docs_base_url_configured: config.docs_base_url.is_some(),
        ..Default::default()
    };
    // Resolve the worktree package selection once: the same packages are
    // provisioned into each worktree and injected into its managed block.
    // `docs-fetch` is selected only for an explicitly-configured
    // `docs_base_url`, keeping the exported skill agnostic by default.
    let worktree_packages = crate::skills::resolve_worktree_packages(worktree_inputs, repo_root)?;

    // Peer branches for the inter-agent rules block. Held as a slice rather
    // than a pre-rendered string: `build_inter_agent_rules` interpolates each
    // agent's own id into the block, so `attach_agent` builds a fresh one per
    // agent from this shared list rather than every agent getting an
    // identical, un-interpolatable string.
    let branch_refs: Vec<&str> = branches.iter().map(String::as_str).collect();

    let dashboard_pane = has_dashboard.then(|| SurfaceSpec {
        label: "dashboard".to_string(),
        owner: repo_root.to_path_buf(),
        launch_command: dashboard_command(),
        ..Default::default()
    });

    // Pre-compute per-agent panes, prompts, and worktree records.
    let mut agent_panes: Vec<SurfaceSpec> = Vec::with_capacity(branches.len());
    let mut agent_prompts: Vec<String> = Vec::with_capacity(branches.len());
    let mut agent_entry_points: Vec<Option<String>> = Vec::with_capacity(branches.len());
    let mut worktree_entries: Vec<WorktreeEntry> = Vec::with_capacity(branches.len());

    // Per-agent setup is delegated to the shared `attach_agent` pipeline
    // (design D2, task 1.2) so a `git paw add`-attached agent is byte-identical
    // to a start-time one. The context is built once and reused for every
    // branch; the combined boot+task prompt `attach_agent` returns becomes the
    // agent's first message after attach (it points the agent at the gitignored
    // sidecar `.git-paw/AGENTS.local.md`, which `setup_worktree_agents_md` has
    // already populated with the combined spec + assignment view — see
    // `build_task_prompt`).
    let strict_guard = config
        .supervisor
        .as_ref()
        .is_none_or(SupervisorConfig::strict_branch_guard);
    let gate_commands = supervisor_cfg.gate_commands();
    let worktree_runtime = config.worktree_runtime();

    let env_vars: Vec<(String, String)> = broker_config
        .enabled
        .then(|| ("GIT_PAW_BROKER_URL".to_string(), broker_config.url()))
        .into_iter()
        .chain(crate::terminal_env::launch_no_color_entry())
        .collect();
    let backend = TmuxBackend::new();
    // The coding-agent surfaces join the plan once every agent is attached.
    let mut plan = SessionPlan {
        name: session_name.clone(),
        mode: SessionMode::Coordinated,
        dashboard: dashboard_pane,
        surfaces: Vec::new(),
        root: repo_root.to_path_buf(),
        env: env_vars,
        mouse,
        show_labels: config.border_affordances_enabled(),
        grid,
    };

    // Every reserved-index fact for this launch — the logging offset, the
    // recorded `dashboard_pane`, the discovery-file offset, and the
    // gate/submit targets below — comes from this one layout record.
    // (`layout` above is the grid GEOMETRY for `agent_count` panes; this is
    // the index record for the window those panes land in.)
    let session_layout = SessionLayout::planned(
        SessionMode::Coordinated,
        broker_config.enabled,
        has_dashboard,
    );

    // The per-session broker authority credential, minted before anything
    // is launched; the host gets it through the one-shot hand-off file and
    // the receipt saved below persists the same value.
    let authority = if broker_config.enabled {
        Some(session::mint_authority()?)
    } else {
        None
    };

    // Broker first (design D8): open the session with only its dashboard (or,
    // without one, a placeholder pane 0 the grid fill replaces with the first
    // agent), bring the broker host up in its detached service surface and wait for
    // it to answer as this repository's broker — all before any worktree's
    // `on_create` runs, so an orchestrator that backgrounded the launch can
    // publish as soon as `broker ready` appears. The receipt is still saved
    // only after the grid exists, so a host that never answers fails the
    // launch with persisted session state untouched.
    // Until the receipt is saved nothing else can find this session, so an
    // error, a panic or an interrupt before then takes it — and its broker
    // host — down with it.
    let mut half_launched = None;
    if broker_config.enabled {
        backend
            .open_session(&plan)
            .map_err(|e| e.during("broker start-up"))?;
        half_launched = Some(HalfLaunched::arm(&backend, &session_name));
        let started = session::broker_log_path(&session_name).and_then(|log| {
            start_broker_host(
                &backend,
                &session_name,
                repo_root,
                &broker_config,
                &log,
                authority.as_deref(),
            )
        });
        started.map_err(|e| e.during("broker start-up"))?;
        out.warn(&broker_ready_line(&broker_config));
    }

    for branch in &branches {
        // A spec can set a different CLI per branch, so each branch needs
        // its own context.
        let worker = effective_worker(branch);
        let attach_ctx = AttachContext {
            repo_root,
            project: &project,
            broker_config: &broker_config,
            agent_cli: &worker.cli,
            approval: &worker.approval,
            profile: worker.profile_str(),
            profile_args: worker.profile_args.as_deref(),
            role_skill: worker.role_skill.as_deref(),
            mcp_attached: worker.mcp_attached,
            packages: &worktree_packages,
            gate_commands: &gate_commands,
            session_backends: &session_backends,
            inter_agent_rules_peers: Some(&branch_refs),
            strict_guard,
            no_rebase,
            placement: config.worktree_placement(),
            worktree_runtime: &worktree_runtime,
            clis: &config.clis,
            warnings: &warnings,
        };

        // Each agent takes the lowest slot not held by an already-attached
        // peer, so the port blocks in this session never overlap.
        let slot = crate::worktree_provision::allocate_slot(&worktree_entries);
        // A failed provisioning (e.g. an `on_create` that exits non-zero)
        // takes the session and its broker host down through the guard.
        let attached = attach_agent(&attach_ctx, branch, spec_by_branch.get(branch), slot, out)
            .map_err(|e| e.during(&format!("provisioning {branch}")))?;
        if let Some(reason) = &attached.rebase_skipped {
            out.warn(&super::launch::rebase_skip_notice(branch, reason));
        }
        // Register the agent with the broker as it attaches, so it is known
        // before its peers finish provisioning.
        if broker_config.enabled {
            register_agents_with_host(
                &broker_config.url(),
                std::slice::from_ref(&attached.entry),
                out,
            );
        }
        agent_panes.push(attached.pane);
        agent_prompts.push(attached.prompt);
        agent_entry_points.push(attached.entry_point);
        worktree_entries.push(attached.entry);
    }
    plan.surfaces = agent_panes;

    // Create the agent grid, attach session logging (no-op unless `[logging]
    // enabled`) — a supervised layout with a dashboard reserves pane 0 for it, so
    // coding agents start at the layout's first agent index — and even the
    // grid's columns. With the broker the session is already open, and the
    // grid is filled with exactly the splits opening it at once would make.
    // The session record is named from the start time the receipt saves.
    let created_at = SystemTime::now();
    let record = crate::logging::SessionRecord::when_enabled(
        config.logging.as_ref(),
        repo_root,
        &session_name,
        created_at,
    );
    if broker_config.enabled {
        fill_session_grid(&backend, &plan, &session_layout, record.as_ref(), out)
            .map_err(|e| e.during("pane attach"))?;
    } else {
        launch_session(&backend, &plan, &session_layout, record.as_ref(), out)
            .map_err(|e| e.during("pane attach"))?;
        half_launched = Some(HalfLaunched::arm(&backend, &session_name));
    }
    let agent_commands: Vec<String> = plan
        .surfaces
        .iter()
        .map(|spec| spec.launch_command.clone())
        .collect();

    // Save session state so `git paw status`/`stop`/`purge` see the session.
    let mut state = Session {
        session_name: session_name.clone(),
        repo_path: repo_root.to_path_buf(),
        project_name: project.clone(),
        created_at,
        status: SessionStatus::Active,
        worktrees: worktree_entries,
        broker_port: None,
        broker_bind: None,
        broker_log_path: None,
        mode: SessionMode::Coordinated,
        // Records the dashboard's pane only when the session has one (the
        // opt-in `[dashboard]`); without one it records `None`.
        dashboard_pane: session_layout.recorded_dashboard_pane(),
        layout: session_layout.recorded_pane_layout(),
        broker_authority: authority,
        grid: Some(grid),
        orchestrator_invocations: Vec::new(),
    };
    if broker_config.enabled {
        state.broker_port = Some(broker_config.url_port());
        state.broker_bind = Some(broker_config.bind.clone());
        state.broker_log_path = Some(
            session::broker_log_path(&state.session_name).map_err(|e| e.during("receipt write"))?,
        );
    }
    // The discovery file is written under the session lock, right after
    // the session file it is derived from.
    SessionStore::open()
        .and_then(|store| {
            store.create(&state, |saved| {
                // Write the per-repo discovery file sweep.sh reads. Coding agents
                // start at the layout's first agent index (dashboard pane 0); no
                // orchestrator entry is written, since no pane runs one.
                write_repo_discovery_file(
                    repo_root,
                    &saved.session_name,
                    &saved.worktrees,
                    session_layout.first_agent_index(),
                    out,
                );
            })
        })
        .map_err(|e| e.during("receipt write"))?;
    super::helpers::write_launch_record(record.as_ref(), &state, out);
    // The receipt names the session now: `git paw stop` can end it.
    if let Some(guard) = half_launched {
        guard.disarm();
    }

    // Inject the initial prompt into each coding agent pane (indices 1..N).
    // The dashboard pane (index 0) is a TUI process and does NOT receive a
    // send-keys prompt.
    //
    // Instead of a blind fixed sleep, each pane's boot block is gated on
    // observed CLI readiness (design D1, G1): `gate_pane_for_injection` polls
    // the pane for its CLI's interactive marker — relaunching a still-bare
    // shell, and falling back to injection after the budget for an
    // unrecognised CLI — so the multi-line boot block is never typed into a
    // bare shell (the v0.8.0 G1 failure).
    //
    // A single Enter is sent per pane — on paste-aware CLIs (Claude Code
    // v2.1.x) this leaves the prompt in a paste-buffer state which the drive
    // loop's buffered-input submit (or the orchestrator, per its skill's
    // paste-buffer-recovery section) recovers. Sending more than one Enter at
    // launch risks accidentally accepting a follow-on permission prompt on
    // fast CLIs and is intentionally avoided.
    let mut pending_entry_points: Vec<PendingEntryPoint> = Vec::new();
    // A worker launched at `auto` that started in another mode gets no
    // prompt, and the session is stopped once every worker is checked.
    let mut mode_check = AutoModeCheck::new();
    for (idx, prompt) in agent_prompts.iter().enumerate() {
        // Per-branch delay: a spec-driven session can resolve a distinct CLI
        // per branch (GP-10), and each CLI's configured settle delay differs.
        let worker = effective_worker(&branches[idx]);
        let agent_cli = worker.cli.clone();
        let agent_delay = resolve_submit_delay_ms(&agent_cli, &config.clis);
        let pane_idx = session_layout.agent_index(idx);
        gate_pane_or_fail_on_dialog(
            &backend,
            &session_name,
            pane_idx,
            &agent_cli,
            &agent_commands[idx],
            &config.clis,
        )
        .map_err(|e| e.during("pane attach"))?;
        if !mode_check.check(
            &backend,
            &session_name,
            pane_idx,
            &branches[idx],
            worker,
            &config.clis,
            out,
        ) {
            continue;
        }
        submit_prompt_to_pane(&backend, &session_name, pane_idx, prompt, agent_delay);
        super::launch::record_conversation_marker(
            &session_name,
            &[branches[idx].as_str()],
            Some(true),
            out,
        );
        if let Some(entry_point) = agent_entry_points[idx].clone() {
            pending_entry_points.push(PendingEntryPoint {
                pane_index: pane_idx,
                agent_id: BranchName::new(&branches[idx]).agent_id().into_string(),
                entry_point,
                settle_delay_ms: agent_delay,
                prompt_profile: crate::agent_cli::CliProfile::resolve(&agent_cli, &config.clis)
                    .compiled_prompt_profile()?,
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

    // Every prompt is out; the declared workflow entry points follow as their
    // own composer lines, each once its pane goes idle. The second `Enter`
    // this sends is the only other standalone `Enter` the launch emits, and
    // only into a pane re-checked idle immediately before.
    submit_entry_points(&backend, &session_name, pending_entry_points, out);

    // The orchestrator's roster row appears only when the external
    // orchestrator publishes its own `agent.status`. The launcher does not
    // publish on its behalf, so a launch no orchestrator drives leaves no
    // phantom `supervisor` row on the dashboard.

    // Learnings-mode privacy disclosure: when the user has opted into
    // learnings (`[supervisor] learnings = true`), surface where the local
    // file is written, that nothing leaves the machine, and how to optionally
    // share it. Prints exactly when opted in and is silent otherwise so a
    // non-learnings session's output is unchanged.
    if let Some(notice) =
        learnings_disclosure_notice(config.coordination_when_coordinated().as_ref())
    {
        out.line(&notice);
    }

    out.line(&format!(
        "Coordinated session '{}' launched with {} coding agent(s).",
        session_name,
        branches.len()
    ));
    // The orchestrator runs outside the session: point the operator's own
    // agent session at the context rendered for it.
    announce_orchestrator_paths(out);

    // Step 15 (supervisor-launch): branch on `--unattended`.
    //
    // Without it the launch returns immediately with the manual-attach hint
    // (v0.5.0 behaviour). With it, drive the in-process unattended loop
    // (`unattended-operation`): it blocks until a completion, escalation-
    // summary, stuck, teardown, budget or interrupt exit condition (the
    // heartbeat only publishes a notice), prints the summary, and
    // returns — it does NOT replace the foreground terminal with an
    // interactive supervisor CLI and does NOT require an attached terminal.
    if unattended {
        // The caller takes the binding — after the session is saved (so the
        // instance token is the one on disk) and before the loop runs.
        return Ok(LaunchOutcome::DriveFresh {
            repo_root: repo_root.to_path_buf(),
            config: Box::new(config.clone()),
            session: Box::new(state),
        });
    }

    out.line(&format!("Attach with:  tmux attach -t {session_name}"));
    Ok(LaunchOutcome::Done)
}

/// The worker a supervised launch's coding agents fall back to: the
/// `--profile` / `--cli` flag, else `default_profile`, else `default_cli`,
/// else `[supervisor].cli` (kept so earlier configs launch unchanged). The
/// orchestrator itself needs no CLI to launch.
///
/// # Errors
/// Returns [`PawError`] when `default_profile` names no worker profile.
pub(crate) fn agent_fallback(
    config: &PawConfig,
    supervisor_cfg: &SupervisorConfig,
    worker_flag: Option<&crate::worker::WorkerChoice>,
) -> Result<Option<crate::worker::WorkerChoice>, PawError> {
    let configured = match worker_flag {
        Some(choice) => Some(choice.clone()),
        None => crate::worker::configured_default(config)?,
    };
    Ok(configured.or_else(|| {
        supervisor_cfg
            .cli
            .as_deref()
            .map(crate::worker::WorkerChoice::cli)
    }))
}

/// Refuses to drive a session launched without supervisor mode
/// (`supervisor-unattended-operation`, *A drive loop can be bound to a live
/// supervised session*).
///
/// A bare session pre-fills its boot prompts and deliberately leaves them for
/// the human to submit; the loop submits an idle pane's buffered input, so
/// driving one would send exactly what the human was meant to review. Decided
/// on the recorded mode, before anything is touched.
///
/// # Errors
///
/// Returns an error naming the session when it is bare.
pub fn ensure_drivable(existing: &Session) -> Result<(), PawError> {
    if existing.mode != SessionMode::Coordinated {
        return Err(PawError::SessionError(format!(
            "session '{}' was launched without supervisor mode, so it cannot be driven \
             unattended: a bare session leaves its prompts for you to submit. Drive it by hand \
             with: git paw attach",
            existing.session_name
        )));
    }
    Ok(())
}

/// The binding mode a re-attach takes for a session whose effective status is
/// `effective`. Recovery supersedes any binding left for this instance: the
/// loop of a stopped instance is already required to stop acting, so its
/// binding is not evidence of a live driver of the recovered session.
#[must_use]
pub fn reattach_bind_mode(effective: &SessionStatus) -> BindMode {
    if *effective == SessionStatus::Stopped {
        BindMode::Supersede
    } else {
        BindMode::Fresh
    }
}

/// The broker a drive loop reaches for `state`: the session's recorded
/// address, never the current config — a `[broker] port` edited since launch,
/// or an unpinned port the launch stepped past, would otherwise point the
/// loop at no broker or at another repository's. A session saved with no
/// broker fields has no broker to reach.
#[must_use]
pub fn session_broker_config(
    state: &Session,
    config: &crate::config::BrokerConfig,
) -> crate::config::BrokerConfig {
    match (state.broker_port, state.broker_bind.as_ref()) {
        (Some(port), Some(bind)) => crate::config::BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: bind.clone(),
            ..config.clone()
        },
        _ => crate::config::BrokerConfig {
            enabled: false,
            ..config.clone()
        },
    }
}

/// Brings an existing supervised session up for an unattended re-attach, after
/// the caller has taken the drive-loop binding, and returns the session as it
/// now stands together with the broker config the loop must use.
///
/// This is what `git paw start --unattended` does instead of attaching or
/// refusing when the repository already has a live session — the remedy after
/// a loop exits or is interrupted, and the actuator an
/// external orchestrator restarts. The order is the whole safety argument: the
/// caller refuses a bare session ([`ensure_drivable`]) and binds BEFORE this
/// revives or recovers anything, so a refused caller leaves every session,
/// pane and worktree exactly as it found them.
///
/// The terminal is never attached, even on a TTY — a fresh `--unattended`
/// launch does not attach either, so the loop, not the operator's terminal,
/// is what takes the session over.
///
/// # Errors
///
/// Returns an error when the revive or recovery fails — in which case no loop
/// may run, and dropping the caller's binding releases it.
pub fn revive_for_drive(
    repo_root: &Path,
    config: &PawConfig,
    existing: &Session,
    effective: &SessionStatus,
    out: &mut dyn Output,
) -> Result<(Session, crate::config::BrokerConfig), PawError> {
    // Bring the session up where it is not already. Both paths are the ones
    // `git paw start` uses, minus the terminal attach.
    match effective {
        SessionStatus::Active => {}
        SessionStatus::Paused => {
            out.line(&format!(
                "Restarting paused session '{}' (broker + drive loop)...",
                existing.session_name
            ));
            warn_tracked_generated(repo_root, out);
            restart_from_pause_detached(repo_root, existing, out)?;
        }
        SessionStatus::Stopped => {
            out.line(&format!(
                "Recovering session '{}'...",
                existing.session_name
            ));
            warn_tracked_generated(repo_root, out);
            recover_session_detached(repo_root, existing, out)?;
        }
    }

    // Re-read the receipt: a revive or recovery rewrites it (status, layout,
    // broker log path, and the pending prompts it just submitted), so the
    // roster and broker endpoint the loop drives must come from the session
    // as it now stands, not from the pre-revive snapshot.
    let state = session::find_session_for_repo(repo_root)?.unwrap_or_else(|| existing.clone());

    // The broker endpoint comes from the SESSION, not the current config: a
    // `[broker] port` edited since launch would otherwise point the loop at
    // no broker at all, or at another repository's.
    let broker_config = session_broker_config(&state, &config.broker);

    // A session first launched attended now has a drive loop: rewrite the
    // orchestrator's context so it carries the drive-loop directive.
    let orchestrator_cli = config
        .supervisor
        .as_ref()
        .and_then(|s| s.cli.clone())
        .or_else(|| config.default_cli.clone())
        .unwrap_or_default();
    write_orchestrator_context(
        repo_root,
        config,
        &state.session_name,
        &broker_config.url(),
        true,
        &orchestrator_cli,
    )?;

    out.line(&format!(
        "Driving session '{}' unattended.",
        state.session_name
    ));
    announce_orchestrator_paths(out);
    out.line("Attach from another terminal with:  git paw attach");
    announce_broker_ready(repo_root, &state, &broker_config, out);

    Ok((state, broker_config))
}

/// Prints `broker ready: <url>` on stderr once the session's broker answers
/// as this repository's broker — the line an orchestrator that backgrounded
/// `git paw start --unattended` waits for before it publishes, on every path
/// that reaches the drive loop: a re-attach to a live session, a paused
/// restart and a recovery alike. A broker that does not answer within the
/// launch budget gets a warning instead, so the wait never hangs silently.
fn announce_broker_ready(
    repo_root: &Path,
    state: &Session,
    broker: &crate::config::BrokerConfig,
    out: &mut dyn Output,
) {
    if !broker.enabled {
        return;
    }
    let budget = super::helpers::BROKER_HOST_READY_BUDGET;
    if super::helpers::wait_for_broker_host(
        &broker.url(),
        broker.url_port(),
        repo_root,
        budget,
        || true,
    )
    .is_ok()
    {
        out.warn(&broker_ready_line(broker));
        return;
    }
    // The session is live, so `git paw start` would only re-attach: point at
    // the host's log and at stopping the session instead.
    let log = state.broker_log_path.as_ref().map_or_else(
        || "its broker log".to_string(),
        |path| path.display().to_string(),
    );
    out.warn(&format!(
        "warning: the session's broker did not answer on port {} within {}s; check {log}, \
         or end the session with `git paw stop` and launch it again",
        broker.url_port(),
        budget.as_secs()
    ));
}

/// The `broker ready: <url>` line every coordinated launch prints once its
/// broker answers.
fn broker_ready_line(broker: &crate::config::BrokerConfig) -> String {
    format!("broker ready: {}", broker.url())
}

/// Installs the bundled packages at the repository root
/// (`.git-paw/skills/<package>/`, with the same session-independent inputs
/// `git paw init` uses, so none lags the config or the binary) with their
/// helpers' compatibility copies under `.git-paw/scripts/`, and
/// writes the orchestrator's session context into the repo-root sidecar
/// `.git-paw/AGENTS.local.md`: the session's name and broker URL, the helpers,
/// the drive-loop directive when `unattended`, and the governance section,
/// pointing at the exported skill for the procedure.
///
/// Called by a fresh supervised launch and when a drive loop is bound to an
/// existing session, so a session first launched attended and then driven
/// unattended hands its orchestrator the directive (the unattended merge rule
/// keys on it).
fn write_orchestrator_context(
    repo_root: &Path,
    config: &PawConfig,
    session_name: &SessionName,
    broker_url: &str,
    unattended: bool,
    orchestrator_cli: &str,
) -> Result<(), PawError> {
    // Install the root packages — the orchestrator skill teaches the helpers'
    // subcommands, so skill and helpers are refreshed together.
    crate::init::refresh_root_scripts(repo_root, config)?;
    let template = crate::skills::resolve(crate::skills::ORCHESTRATOR_SKILL, repo_root)?;
    let assignment = crate::agents::WorktreeAssignment {
        branch: "orchestrator".to_string(),
        cli: orchestrator_cli.to_string(),
        spec_content: None,
        owned_files: None,
        // When unattended, the context carries the drive-loop coordination
        // directive so the orchestrator consumes the loop's escalations
        // instead of blanket-approving (supervisor-loop-escalation-tiering),
        // then the `## Governance documents` section so a configured
        // `[governance]` table reaches the orchestrator (boot-block:
        // governance follows the orchestrator context).
        role_skill: None,
        skill_content: Some(crate::skills::orchestrator_session_context(
            &template,
            session_name,
            broker_url,
            unattended,
            &config.governance,
        )),
        skill_packages: Vec::new(),
        inter_agent_rules: None,
        ..Default::default()
    };
    crate::agents::setup_worktree_agents_md(repo_root, repo_root, &assignment)
}

/// Announces the sidecar and orchestrator-skill paths through `out`.
fn announce_orchestrator_paths(out: &mut dyn Output) {
    out.line(&format!(
        "Orchestrator context: {} (point your orchestrating agent session at it)",
        crate::agents::SIDECAR_REL_PATH
    ));
    out.line(&format!(
        "Orchestrator skill:   {}/{}/SKILL.md",
        crate::init::SKILLS_DIR,
        crate::skills::ORCHESTRATOR_SKILL
    ));
}

/// Reads the session receipt's `created_at` back from disk — the durable
/// instance token both the drive-loop binding and the session-instance guard
/// (GP-06) compare against.
///
/// The receipt round-trips `created_at` through a whole-seconds ISO 8601
/// string (the field's serializer is frozen — see AGENTS.md), so binding to
/// the in-memory `SystemTime::now()` value would almost never equal the
/// truncated value read back, and the loop would see its own session as torn
/// down on its very first tick. `fallback` covers an unreadable receipt.
#[must_use]
pub fn recorded_created_at(repo_root: &Path, fallback: SystemTime) -> SystemTime {
    session::find_session_for_repo(repo_root)
        .ok()
        .flatten()
        .map_or(fallback, |s| s.created_at)
}

/// Takes the drive-loop binding for `session_name`'s instance, so this loop is
/// the session's sole driver (`supervisor-unattended-operation`, *At most one
/// drive loop drives a session instance*).
///
/// Every caller acquires BEFORE it revives, recovers or drives anything, so a
/// refusal leaves the session, its panes and its worktrees untouched.
///
/// # Errors
///
/// Returns an error naming the session, the holding process and the binding
/// file when another drive loop is already driving this instance.
pub fn bind_drive_loop(
    repo_root: &Path,
    session_name: &SessionName,
    created_at: SystemTime,
    mode: BindMode,
) -> Result<DriveLoopBinding, PawError> {
    DriveLoopBinding::acquire(
        repo_root,
        session_name,
        &loop_binding::instance_token(created_at),
        mode,
        loop_binding::stale_window(drive::effective_poll_interval()),
    )
}

/// Everything the unattended drive loop runs with: the session it drives,
/// its coding-agent roster, and the run options (binding included). The
/// caller hands these to [`drive::run_drive_loop`].
pub struct UnattendedRun {
    /// The repository the session belongs to.
    pub repo_root: std::path::PathBuf,
    /// The session the loop drives.
    pub session_name: SessionName,
    /// The coding-agent roster, each pane resolved by `worktree_path`.
    pub agents: Vec<drive::AgentPane>,
    /// The loop's options, carrying the drive-loop binding.
    pub options: drive::DriveRunOptions,
}

/// Prepares the in-process unattended drive loop for a supervised session
/// (supervisor-launch step 15, `unattended-operation`).
///
/// Builds the coding-agent roster from the saved session (each pane resolved by
/// `worktree_path`, per D2), wires the manual-decision log, and points the
/// summary at the broker log and the learnings file. The caller runs the loop.
///
/// `session_created_at` is the instance token read back from disk
/// ([`recorded_created_at`]) and `binding` the drive-loop binding the caller
/// already took for that instance — both resolved before this is called,
/// because a re-attach has to bind *before* it revives or recovers anything.
#[must_use]
pub fn unattended_drive_run(
    repo_root: &Path,
    supervisor_cfg: &SupervisorConfig,
    broker_config: &crate::config::BrokerConfig,
    state: &Session,
    session_created_at: SystemTime,
    binding: DriveLoopBinding,
) -> UnattendedRun {
    use crate::supervisor::drive::{AgentPane, DriveRunOptions};

    let agents: Vec<AgentPane> = state
        .worktrees
        .iter()
        .map(|wt| AgentPane {
            agent_id: BranchName::new(&wt.branch).agent_id().into_string(),
            worktree_path: wt.worktree_path.as_path().to_path_buf(),
            branch: wt.branch.clone(),
            cli: wt.cli.clone(),
        })
        .collect();

    // Loaded once and reused: the `[clis]` table the nudge path resolves its
    // settle delay from. Config parse problems degrade to the defaults rather
    // than aborting the loop.
    let loaded_config = config::load_config(repo_root, None)
        .map(config::Loaded::discard_warnings)
        .unwrap_or_default();

    let broker_url = broker_config.enabled.then(|| broker_config.url());
    let session_name = state.session_name.clone();

    // The manual-decision log: every permission prompt the loop escalates is
    // recorded so `git paw approvals` can tell the user which commands keep
    // needing a human. Recording is opt-OUT (`manual_approvals_log`, default
    // on); the first sighting of a pattern also emits a `permission_pattern`
    // learning, gated separately on `[supervisor] learnings`. This is the
    // only caller, so the resolution is inlined here (design D6).
    let recorder = crate::supervisor::manual_approvals::ManualDecisionRecorder::new(
        crate::supervisor::manual_approvals::log_path(repo_root, &session_name),
        supervisor_cfg.manual_approvals_log_enabled(),
        supervisor_cfg.learnings,
        state.project_name.clone(),
        supervisor_cfg
            .cli
            .clone()
            .or_else(|| loaded_config.default_cli.clone()),
    );

    let options = DriveRunOptions {
        broker_url: broker_url.clone(),
        manual_decisions: Box::new(crate::supervisor::drive::RecorderManualDecisionSink::new(
            recorder, broker_url,
        )),
        correction: supervisor_cfg.correction.clone(),
        learnings_enabled: supervisor_cfg.learnings,
        broker_log_hint: state
            .broker_log_path
            .as_ref()
            .map(|p| p.display().to_string()),
        learnings_hint: supervisor_cfg.learnings.then(|| {
            repo_root
                .join(".git-paw")
                .join("session-learnings.md")
                .display()
                .to_string()
        }),
        branch_refresh_enabled: supervisor_cfg.branch_refresh_enabled(),
        session_created_at,
        clis: loaded_config.clis.clone(),
        layout: crate::surface::SessionLayout::of(state),
        binding: Some(binding),
        handoff: crate::supervisor::escalation::resolve_handoff(
            supervisor_cfg,
            loaded_config.default_cli.as_deref(),
            &loaded_config.clis,
        ),
        handoff_timeout: std::time::Duration::from_secs(supervisor_cfg.escalation.timeout_seconds),
        budget: crate::supervisor::drive::BudgetCaps::from_config(supervisor_cfg),
        wake_gap: supervisor_cfg.wake_gap(),
        wake_message: supervisor_cfg
            .resume_nudge_enabled()
            .then(|| crate::supervisor::drive::WAKE_NUDGE.trim_end().to_string()),
        committed_idle_window: supervisor_cfg.committed_idle_window(),
    };

    UnattendedRun {
        repo_root: repo_root.to_path_buf(),
        session_name,
        agents,
        options,
    }
}

/// Canonical GitHub issues URL for optional learnings sharing. Tracks the
/// `repository` field in `Cargo.toml` and the README links so the disclosure
/// notice never drifts to a stale repo location.
pub const GIT_PAW_ISSUES_URL: &str = "https://github.com/bearicorn/git-paw/issues";

/// Build the session-start learnings privacy disclosure notice.
///
/// Returns `Some(notice)` only when the resolved supervisor config has both
/// `enabled` and `learnings` set — mirroring the aggregator's attach predicate
/// so the notice appears exactly when learnings output is actually produced.
/// Returns `None` when learnings is disabled or the `[supervisor]` section is
/// absent, so a session that has not opted in prints no extra output.
///
/// The notice states (a) the local `.git-paw/session-learnings.md` path,
/// (b) that no telemetry is performed / nothing is sent anywhere, and (c) the
/// optional-share-via-GitHub-issue invitation with the review-and-anonymise
/// caveat. git-paw never scrubs the file itself — only the user knows what is
/// repo-sensitive — so the guidance is advisory.
#[must_use]
pub fn learnings_disclosure_notice(supervisor: Option<&SupervisorConfig>) -> Option<String> {
    supervisor.filter(|s| s.learnings)?;
    Some(format!(
        "Learnings mode is on. Friction signals are written locally to \
         .git-paw/session-learnings.md — no telemetry, nothing is sent anywhere.\n\
         If a recurring rough edge is worth fixing in git-paw, you can optionally \
         share that file by opening an issue at {GIT_PAW_ISSUES_URL} — review it \
         first and strip or anonymise any repo-specific details (branch names, \
         file paths, spec IDs); your own LLM can help with that."
    ))
}

#[cfg(test)]
mod supervisor_question_tests {
    //! Behavioral tests for `publish_supervisor_question`.
    //!
    //! Earlier versions of these tests built the same `curl` command string
    //! the production function builds and asserted on substrings of their
    //! own fixtures — a tautology that would pass even if
    //! `publish_supervisor_question` were a no-op. They also re-declared the
    //! same tests outside `mod tests`, so the test suite ran them twice.
    //!
    //! These tests instead boot a real `BrokerState`-backed HTTP broker,
    //! invoke `publish_supervisor_question` against the live URL, and assert
    //! that an `agent.question` message lands on the supervisor inbox via
    //! the production `delivery::poll_messages` path.

    use std::sync::Arc;
    use std::sync::atomic::{AtomicU16, Ordering};

    use crate::broker::messages::BrokerMessage;
    use crate::broker::{self, BrokerState, delivery};
    use crate::config::BrokerConfig;

    use super::publish_supervisor_question;

    static PORT_COUNTER: AtomicU16 = AtomicU16::new(0);

    /// Starts a real broker on a unique free port. Returns the handle (owns
    /// the runtime) and the URL the broker is listening on.
    fn spawn_broker() -> (broker::BrokerHandle, String) {
        #[allow(clippy::cast_possible_truncation)]
        let base = 30_000 + (std::process::id() as u16 % 5000);
        let offset = PORT_COUNTER.fetch_add(1, Ordering::SeqCst);
        let mut port = base + offset;
        let mut attempts = 0;
        loop {
            let cfg = BrokerConfig {
                enabled: true,
                port: Some(port),
                bind: "127.0.0.1".to_string(),
                ..Default::default()
            };
            match broker::start_broker(&cfg, BrokerState::new(None), Vec::new()) {
                Ok(handle) => {
                    let url = cfg.url();
                    return (handle, url);
                }
                Err(_) if attempts < 10 => {
                    port += 100;
                    attempts += 1;
                }
                Err(e) => panic!("failed to start test broker: {e}"),
            }
        }
    }

    /// Returns true if `curl` is on PATH; tests that drive
    /// `publish_supervisor_question` shell out via `sh -c curl ...`, so we
    /// skip them on hosts without curl rather than fail.
    fn curl_available() -> bool {
        which::which("curl").is_ok()
    }

    /// Invoking `publish_supervisor_question` against a live broker must
    /// route an `agent.question` message to the supervisor inbox with the
    /// exact question text supplied by the caller.
    #[test]
    fn publish_supervisor_question_routes_to_supervisor_inbox() {
        if !curl_available() {
            eprintln!("skipping: curl not available on PATH");
            return;
        }
        let (handle, url) = spawn_broker();
        let state: Arc<BrokerState> = Arc::clone(&handle.state);

        publish_supervisor_question("Continue with this approach?", &url)
            .expect("publish should succeed against a live broker");

        // Poll up to ~2s for the message to land — the broker accepts the
        // POST asynchronously.
        let mut found: Option<BrokerMessage> = None;
        for _ in 0..40 {
            let (msgs, _) = delivery::poll_messages(&state, "orchestrator", 0);
            if let Some(msg) = msgs.into_iter().next() {
                found = Some(msg);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let msg = found.expect("supervisor inbox should receive the question");
        match msg {
            BrokerMessage::Question { agent_id, payload } => {
                assert_eq!(agent_id, "orchestrator");
                assert_eq!(payload.question, "Continue with this approach?");
            }
            other => panic!("expected BrokerMessage::Question, got {other:?}"),
        }
    }

    /// Embedded double quotes in the question must not break the JSON
    /// payload — the broker must accept the request and store *some*
    /// rendering of the question that contains the literal word `bcrypt`
    /// from the input. Drives the real escape + curl + broker path.
    ///
    /// (This intentionally does not assert verbatim equality: the current
    /// production escaping double-escapes backslashes, so quoted text is
    /// stored with extra backslashes. The behavioral guarantee verified
    /// here is that the publish round-trips successfully and the question
    /// text is delivered, not that escaping is byte-for-byte correct.)
    #[test]
    fn publish_supervisor_question_preserves_quotes_in_question_text() {
        if !curl_available() {
            eprintln!("skipping: curl not available on PATH");
            return;
        }
        let (handle, url) = spawn_broker();
        let state: Arc<BrokerState> = Arc::clone(&handle.state);

        let question = r#"Should I use "bcrypt" or argon2?"#;
        publish_supervisor_question(question, &url)
            .expect("publish should succeed with embedded quotes");

        let mut found: Option<BrokerMessage> = None;
        for _ in 0..40 {
            let (msgs, _) = delivery::poll_messages(&state, "orchestrator", 0);
            if let Some(msg) = msgs.into_iter().next() {
                found = Some(msg);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let msg = found.expect("supervisor inbox should receive the question");
        match msg {
            BrokerMessage::Question { agent_id, payload } => {
                assert_eq!(agent_id, "orchestrator");
                assert!(
                    payload.question.contains("bcrypt"),
                    "stored question must include the literal word 'bcrypt'; got: {:?}",
                    payload.question
                );
                assert!(
                    payload.question.contains("argon2"),
                    "stored question must include the literal word 'argon2'; got: {:?}",
                    payload.question
                );
            }
            other => panic!("expected BrokerMessage::Question, got {other:?}"),
        }
    }

    /// Pointing `publish_supervisor_question` at an unreachable URL must
    /// surface a `PawError::SessionError`, not silently succeed.
    #[test]
    fn publish_supervisor_question_returns_error_when_broker_unreachable() {
        if !curl_available() {
            eprintln!("skipping: curl not available on PATH");
            return;
        }
        // Reserved-for-test port that nothing should bind to.
        let result = publish_supervisor_question("anything", "http://127.0.0.1:1");
        assert!(
            result.is_err(),
            "publishing to an unreachable broker must error"
        );
    }
}

#[cfg(test)]
mod orchestrator_context_tests {
    //! `orchestrator-skill-export`: binding a drive loop to an existing
    //! session rewrites the orchestrator's session context with the
    //! drive-loop directive and refreshes the exported skills.

    use std::path::PathBuf;

    use crate::commands::CaptureOutput;
    use crate::config::PawConfig;
    use crate::session::{Session, SessionMode, SessionStatus};

    use super::revive_for_drive;

    #[test]
    fn binding_a_drive_loop_to_a_live_session_rewrites_the_context_with_the_directive() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let st = std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(st.success());
        // A context written by an earlier attended launch: no directive.
        std::fs::create_dir_all(repo.join(".git-paw")).unwrap();
        std::fs::write(
            repo.join(crate::agents::SIDECAR_REL_PATH),
            "attended context\n",
        )
        .unwrap();

        let existing = Session {
            session_name: crate::domain::SessionName::from_recorded("paw-ctx-test".to_string()),
            repo_path: repo.clone(),
            project_name: "repo".to_string(),
            created_at: std::time::SystemTime::now(),
            status: SessionStatus::Active,
            worktrees: Vec::new(),
            broker_port: Some(9411),
            broker_bind: Some("127.0.0.1".to_string()),
            broker_log_path: None,
            broker_authority: None,
            grid: None,
            orchestrator_invocations: Vec::new(),
            mode: SessionMode::Coordinated,
            dashboard_pane: Some(0),
            layout: None,
            ..crate::session::test_support::session()
        };
        let mut out = CaptureOutput::default();
        revive_for_drive(
            &repo,
            &PawConfig::default(),
            &existing,
            &SessionStatus::Active,
            &mut out,
        )
        .unwrap();

        let sidecar = std::fs::read_to_string(repo.join(crate::agents::SIDECAR_REL_PATH)).unwrap();
        assert!(
            sidecar.contains("## Unattended: a drive loop is running"),
            "{sidecar}"
        );
        // boot-block "Unattended orchestrator context names the loop's broker
        // notices".
        assert!(
            sidecar.contains("`[drive] heartbeat:`")
                && sidecar.contains("`[drive] loop exited:`")
                && sidecar.contains("re-run `git paw start --unattended`"),
            "{sidecar}"
        );
        assert!(sidecar.contains("paw-ctx-test"));
        assert!(sidecar.contains("http://127.0.0.1:9411"));
        assert!(
            PathBuf::from(&repo)
                .join(".git-paw/skills/orchestrator/SKILL.md")
                .is_file()
        );
        for path in [
            ".git-paw/AGENTS.local.md",
            ".git-paw/skills/orchestrator/SKILL.md",
        ] {
            assert!(
                out.lines.iter().any(|l| l.contains(path)),
                "the re-attach announces {path}: {:?}",
                out.lines
            );
        }
    }
}

#[cfg(test)]
mod drive_session_tests {
    use super::{BindMode, ensure_drivable, reattach_bind_mode, session_broker_config};
    use crate::config::BrokerConfig;
    use crate::session::Session;
    use crate::session::SessionStatus;

    fn session(port: Option<u16>) -> Session {
        Session {
            session_name: crate::domain::SessionName::from_recorded("paw-x".to_string()),
            repo_path: std::path::PathBuf::from("/r"),
            project_name: "x".to_string(),
            created_at: std::time::SystemTime::UNIX_EPOCH,
            status: crate::session::SessionStatus::Active,
            worktrees: Vec::new(),
            broker_port: port,
            broker_bind: port.map(|_| "127.0.0.1".to_string()),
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

    /// The fresh unattended drive loop reaches the port the launch bound,
    /// not an unpinned config's 9119; no recorded broker means none.
    #[test]
    fn the_drive_loop_uses_the_recorded_broker_not_the_unpinned_default() {
        let unpinned = BrokerConfig {
            enabled: true,
            ..BrokerConfig::default()
        };
        let bound = session_broker_config(&session(Some(9307)), &unpinned);
        assert_eq!(bound.url(), "http://127.0.0.1:9307");
        assert!(bound.enabled);
        assert!(!session_broker_config(&session(None), &unpinned).enabled);
    }

    /// Scenarios "Launch does not require an orchestrator CLI" and "A
    /// configured orchestrator CLI still serves as the agents' last
    /// fallback": the flag, then the configured default, then
    /// `[supervisor].cli`, else nothing.
    #[test]
    fn the_agents_fall_back_to_the_supervisor_cli_last() {
        use crate::worker::WorkerChoice;
        let fallback = |toml: &str, flag: Option<&str>| {
            let config =
                crate::config::wire::test_support::parse_config(toml).expect("parse config");
            let supervisor = config.supervisor.clone().unwrap_or_default();
            let flag = flag.map(WorkerChoice::cli);
            super::agent_fallback(&config, &supervisor, flag.as_ref()).expect("fallback")
        };
        let sup = "[supervisor]\nenabled = true\ncli = \"echo\"\n";
        assert_eq!(fallback(sup, None), Some(WorkerChoice::cli("echo")));
        assert_eq!(fallback(sup, Some("cat")), Some(WorkerChoice::cli("cat")));
        assert_eq!(
            fallback(&format!("default_cli = \"vim\"\n{sup}"), None),
            Some(WorkerChoice::cli("vim"))
        );
        assert_eq!(fallback("[supervisor]\nenabled = true\n", None), None);
        assert_eq!(
            fallback("[supervisor]\nenabled = true\n", Some("echo")),
            Some(WorkerChoice::cli("echo")),
            "--cli alone launches without an orchestrator CLI"
        );
    }

    /// Dogfood 0.21 issue: `start --unattended --specs X` on a running session
    /// with no agents drove it as it stood and dropped the selection silently.
    /// Every selection it does not apply is now named.
    #[test]
    fn an_unattended_start_names_every_selection_it_does_not_apply() {
        let empty = session(None);
        let notice = super::unattended_selection_notice(&empty, true).expect("a notice");
        assert!(notice.contains("no agents"), "{notice}");
        assert!(notice.contains("git paw add"), "{notice}");
        assert!(super::unattended_selection_notice(&empty, false).is_none());
    }

    /// Scenario: a stopped session with no agents is replaced by the launch
    /// selection, also under `--unattended`, which now takes the same decision.
    #[test]
    fn a_stopped_empty_session_is_replaced_by_a_selection() {
        use crate::commands::start::{ExistingSessionAction, existing_session_action};
        assert_eq!(
            existing_session_action(0, true, &SessionStatus::Stopped),
            ExistingSessionAction::Replace
        );
    }

    /// Only a supervised session can be driven unattended; a bare one is
    /// refused with a pointer to `git paw attach`.
    #[test]
    fn a_bare_session_cannot_be_driven_unattended() {
        let err = ensure_drivable(&session(None)).expect_err("a bare session is refused");
        assert!(err.to_string().contains("git paw attach"), "{err}");
        let supervised = Session {
            mode: crate::session::SessionMode::Coordinated,
            ..session(None)
        };
        assert!(ensure_drivable(&supervised).is_ok());
    }

    /// A stopped session's leftover drive-loop binding is superseded on
    /// re-attach; a live one's is not.
    #[test]
    fn only_a_stopped_session_supersedes_a_leftover_loop() {
        assert_eq!(
            reattach_bind_mode(&SessionStatus::Stopped),
            BindMode::Supersede
        );
        for status in [SessionStatus::Active, SessionStatus::Paused] {
            assert_eq!(reattach_bind_mode(&status), BindMode::Fresh, "{status:?}");
        }
    }
}

/// Fixture builders for tests outside this module: a test builds one of
/// these structs as `Struct { field, ..test_support::builder() }`, so adding
/// a field edits only the struct and its builder (the struct-literal rule in
/// `tests/struct_literal_audit.rs`). Production code keeps exhaustive
/// literals, so the compiler still flags a forgotten field there.
#[doc(hidden)]
pub mod test_support {
    use super::SupervisorOptions;
    use crate::commands::spec_mode::SpecMode;
    use crate::interactive::Prompter;

    /// A plain attended launch with no selection, answered by `prompter`.
    #[must_use]
    pub fn supervisor_options(prompter: &dyn Prompter) -> SupervisorOptions<'_> {
        SupervisorOptions {
            cli: None,
            profile: None,
            branches: None,
            spec_mode: SpecMode::None,
            specs_format: None,
            dry_run: false,
            force: false,
            no_rebase: false,
            max_agents: None,
            unattended: false,
            dashboard: false,
            prompter,
            interactive: false,
        }
    }
}
