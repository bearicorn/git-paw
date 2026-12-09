//! Per-agent launch primitives shared by every launch path: attaching one
//! agent's worktree ([`attach_agent`]), composing its first prompt, gating
//! and submitting that prompt into its pane, and writing the per-repo
//! discovery file `sweep.sh` reads.

use std::path::Path;

use crate::agent_cli::{CliProfile, LaunchSession};
use crate::config;
use crate::domain::SessionName;
use crate::error::PawError;
use crate::git;
use crate::session::{self, Session, SessionStatus, WorktreeEntry};
use crate::tmux;

use super::Output;
use super::purge::created_branch_base;
use super::resume_summary::ResumeFacts;

/// Whether this launch has a dashboard: `--dashboard`, else `[dashboard]
/// enabled`, and only when the session runs the broker, since the dashboard
/// is a broker client.
///
/// # Errors
///
/// `--dashboard` on a launch that runs no broker: the flag asked for a pane
/// the launch cannot give, so it is refused before anything is created. A
/// dashboard enabled only by config is dropped silently instead.
pub(crate) fn launch_has_dashboard(
    flag: bool,
    config: &config::PawConfig,
    broker_enabled: bool,
) -> Result<bool, PawError> {
    if flag && !broker_enabled {
        return Err(PawError::ConfigError(
            "--dashboard needs the broker: set [broker] enabled = true, or start in \
             coordinated mode with the broker enabled"
                .to_string(),
        ));
    }
    let configured = config
        .dashboard
        .as_ref()
        .is_some_and(config::DashboardConfig::is_enabled);
    Ok(broker_enabled && (flag || configured))
}

/// What a launch left for its caller to do with the terminal.
///
/// A launch command never attaches, reattaches, refuses on a terminal check
/// or runs the drive loop; it reports which of those the caller owes.
#[derive(Debug)]
pub enum LaunchOutcome {
    /// Nothing to attach: a dry run, nothing to launch, or a supervised launch
    /// (which prints its own attach hint and returns).
    Done,
    /// A session is up — launched, restarted from pause, or recovered. The
    /// caller attaches when interactive, else prints the detached hint.
    Attach {
        /// The tmux session to attach to.
        session_name: SessionName,
        /// The resume summary facts, one per agent, when an existing session
        /// was restarted or recovered; empty for a fresh launch.
        resume: Vec<ResumeFacts>,
    },
    /// The repository already has a live session. The caller reattaches when
    /// interactive, else refuses rather than fork a parallel session.
    AlreadyRunning {
        /// The running tmux session.
        session_name: SessionName,
        /// The resume summary facts, one per (running) agent.
        resume: Vec<ResumeFacts>,
    },
    /// `--unattended` launched a fresh supervised session. The caller takes
    /// the drive-loop binding and runs the loop on it.
    DriveFresh {
        /// The repository the session belongs to.
        repo_root: std::path::PathBuf,
        /// The config the launch ran with, which the loop runs with too.
        config: Box<config::PawConfig>,
        /// The session as saved.
        session: Box<Session>,
    },
    /// `--unattended` found an existing session and touched nothing. The
    /// caller refuses a bare session, takes the binding, revives, then runs
    /// the loop.
    DriveExisting {
        /// The repository the session belongs to.
        repo_root: std::path::PathBuf,
        /// The config the command ran with, which the loop runs with too.
        config: Box<config::PawConfig>,
        /// The existing session's receipt.
        existing: Box<Session>,
        /// Its effective status (active, paused or stopped).
        status: SessionStatus,
    },
}

pub(crate) use crate::task_prompts::TaskPrompt;

/// Renders the task prompt for an agent's spec assignment (or the no-spec
/// fallback when its branch has none).
///
/// Pure: the entry's backend renders its own bundled templates
/// ([`SpecBackend::task_prompt`](crate::specs::SpecBackend::task_prompt)),
/// substituting `{{SIDECAR_REL_PATH}}` and `{{SPEC_ID}}`. No command name is
/// written here; a backend that declares no entry-point template yields
/// `entry_point: None` and its launch types no second line.
///
/// Every template points the agent at the gitignored sidecar
/// ([`SIDECAR_REL_PATH`](crate::agents::SIDECAR_REL_PATH)) — the combined
/// view of the project's `AGENTS.md` plus the agent's assignment and
/// coordination rules — rather than embedding any portion of the spec body,
/// which would both duplicate content and risk the paste-buffer trap. No
/// prose names an artifact directory: the `OpenSpec` workflow command finds
/// its change itself, and the other formats' sidecars already carry the full
/// assignment inline.
///
/// **Prerequisite:** callers SHALL ensure `setup_worktree_agents_md` has run
/// for the worktree before the resulting prompt is injected. The prompt's
/// guidance is non-actionable if the sidecar is missing.
pub(crate) fn build_task_prompt(spec_entry: Option<&crate::specs::SpecEntry>) -> TaskPrompt {
    match spec_entry {
        Some(entry) => entry.backend.backend().task_prompt(entry),
        None => crate::task_prompts::templates_for(None).render(""),
    }
}

/// The bundled worktree rule every launch prompt ends with, carrying the
/// `{{WORKTREE_ROOT}}` placeholder.
pub(crate) const WORKTREE_ROOT_RULE: &str = include_str!("../../assets/worktree-root-rule.md");

/// Composes the single prompt git-paw injects into one agent pane at launch:
/// the boot block (when the broker is enabled), the task prompt's prose (when
/// the agent has an assignment), and — always, last — the worktree rule
/// naming `worktree_root`, joined by blank lines.
///
/// Every injecting path goes through here (the bare pre-fill with no prose,
/// spec-driven and supervised `start`, and `git paw add`), so a spec-driven
/// launch's prompt stays byte-identical to the supervisor path's for the same
/// branch, broker config and spec entry (`start-spec-launch-parity`) and no
/// path can forget the rule. The rule is placed last for recency: it is the
/// constraint the agent must still be holding when it starts editing
/// (`boot-block`, "Launch prompts name the agent's worktree root").
pub(crate) fn compose_launch_prompt(
    boot_block: Option<&str>,
    prose: Option<&str>,
    worktree_root: &Path,
) -> String {
    let rule = WORKTREE_ROOT_RULE.replace("{{WORKTREE_ROOT}}", &worktree_root.to_string_lossy());
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    parts.extend(boot_block);
    parts.extend(prose);
    parts.push(&rule);
    parts.join("\n\n")
}

/// The launch warnings one launch has emitted. A launch resolves the same CLI
/// more than once (pre-flight, then per pane), so each CLI warns once per
/// launch, through that launch's own output sink.
#[derive(Debug, Default)]
pub(crate) struct LaunchWarnings {
    warned: std::collections::HashSet<String>,
}

impl LaunchWarnings {
    /// The profile `resolved` carries, after emitting its warning through
    /// `out` unless this launch already emitted it for that CLI.
    pub(crate) fn admit(
        &mut self,
        resolved: crate::agent_cli::Resolved,
        out: &mut dyn Output,
    ) -> CliProfile {
        resolved.into_profile(|profile, warning| {
            if self.warned.insert(profile.id().to_string()) {
                out.warn(&warning);
            }
        })
    }
}

/// Per-session context for [`attach_agent`] — the values shared across every
/// agent attached to a single session. `supervisor` builds it once before
/// its per-branch loop; `add` builds it once for the single new agent.
pub(crate) struct AttachContext<'a> {
    /// Repository root the worktrees hang off.
    pub(crate) repo_root: &'a Path,
    /// Human-readable project name (worktree-path convention).
    pub(crate) project: &'a str,
    /// Broker config (drives skill rendering, hook install, boot block).
    pub(crate) broker_config: &'a crate::config::BrokerConfig,
    /// Coding-agent CLI id (no flags).
    pub(crate) agent_cli: &'a str,
    /// Effective approval level the pane command's flags are resolved for:
    /// the worker profile's `approval`, else the worker default.
    pub(crate) approval: &'a config::ApprovalLevel,
    /// The worker profile this agent launches with, recorded on its entry.
    pub(crate) profile: Option<&'a str>,
    /// The worker profile's `args`, placed after the CLI's own `args`.
    pub(crate) profile_args: Option<&'a str>,
    /// The worker profile's role skill, written after the coordination skill.
    pub(crate) role_skill: Option<&'a str>,
    /// Whether this launch attaches git-paw's MCP server to the worker's CLI.
    pub(crate) mcp_attached: bool,
    /// The worktree package selection with resolved templates
    /// ([`crate::skills::resolve_worktree_packages`]): provisioned into the
    /// worktree and injected into its managed block alike.
    pub(crate) packages: &'a [crate::skills::ResolvedPackage],
    /// Gate-command substitutions for skill rendering.
    pub(crate) gate_commands: &'a crate::skills::GateCommands<'a>,
    /// Distinct spec backends in the session (for `{{SPEC_PATH_DOCTRINE}}`).
    pub(crate) session_backends: &'a [crate::specs::SpecBackendKind],
    /// Peer branches to build the inter-agent rules block from (`None` for the
    /// bare/no-rules case). Held as the raw branch list rather than a
    /// pre-rendered string so `attach_agent` can build a fresh block per
    /// agent — `build_inter_agent_rules` interpolates each agent's own id
    /// into the block, so the same string cannot be shared across agents.
    pub(crate) inter_agent_rules_peers: Option<&'a [&'a str]>,
    /// Whether the broker git hooks enforce the strict branch guard.
    pub(crate) strict_guard: bool,
    /// Skip rebasing the branch onto the default branch on worktree create.
    pub(crate) no_rebase: bool,
    /// Worktree placement (child vs sibling) for `create_worktree`.
    pub(crate) placement: crate::config::WorktreePlacement,
    /// Resolved `[worktree]` runtime-provisioning config (env-file copies and
    /// port allocation). Inert when neither sub-table is configured.
    pub(crate) worktree_runtime: &'a crate::config::WorktreeConfig,
    /// The full `[clis.<name>]` table `agent_cli` resolves its record from.
    pub(crate) clis: &'a std::collections::HashMap<String, config::CustomCli>,
    /// The launch's emitted warnings, shared with its pre-flight resolution.
    pub(crate) warnings: &'a std::cell::RefCell<LaunchWarnings>,
}

impl AttachContext<'_> {
    /// The worker this context launches, as a [`crate::worker::WorkerLaunch`].
    pub(crate) fn worker(&self) -> crate::worker::WorkerLaunch {
        crate::worker::WorkerLaunch {
            cli: self.agent_cli.to_string(),
            profile: self
                .profile
                .and_then(|p| crate::config::ProfileName::new(p).ok()),
            profile_args: self.profile_args.map(str::to_string),
            approval: *self.approval,
            role_skill: self.role_skill.map(str::to_string),
            mcp_attached: self.mcp_attached,
        }
    }
}

/// Artifacts produced by attaching one agent's worktree: the tmux pane spec to
/// splice into the session, the initial boot+task prompt to submit, and the
/// session-JSON worktree entry to register.
pub(crate) struct AttachedAgent {
    /// Surface spec (label, owning worktree, launch command) for the layout.
    pub(crate) pane: crate::terminal::SurfaceSpec,
    /// Composed boot block + task prose + worktree rule to inject into the
    /// pane as its first message.
    pub(crate) prompt: String,
    /// The workflow entry point to submit as a second composer line once the
    /// pane goes idle, when this agent's spec format declares one.
    pub(crate) entry_point: Option<String>,
    /// Session-JSON worktree record for `status` / `stop` / `purge`.
    pub(crate) entry: WorktreeEntry,
    /// Reason the creation-time rebase was skipped. Each caller words its own
    /// notice.
    pub(crate) rebase_skipped: Option<String>,
}

/// The CLI hint ending a launch's rebase-skip notice. MCP `start_session`
/// has no `--no-rebase`, so it strips this from its warnings.
pub(crate) const REBASE_SKIP_CLI_HINT: &str = " Pass --no-rebase to launch without a rebase.";

/// The stderr notice a launch prints when `branch`'s rebase was skipped.
pub(crate) fn rebase_skip_notice(branch: &str, reason: &str) -> String {
    format!("notice: rebase skipped for '{branch}': {reason}.{REBASE_SKIP_CLI_HINT}")
}

/// Performs the per-worktree setup `git paw start` (supervisor mode) does for a
/// single agent: create or reuse the worktree, render the coordination skill +
/// spec body into the worktree `AGENTS.md`, install the broker git hooks, and
/// build the pane spec, boot+task prompt, and session entry.
///
/// Factored out of `supervisor`'s per-branch loop (design D2, task 1.2) so
/// `supervisor` (looping over every branch) and `add` (once, for the
/// new branch) share one implementation — guaranteeing an added agent is
/// byte-identical to a start-time agent and that future boot-prompt fixes only
/// have to land here.
///
/// # Errors
///
/// Refuses an ambiguous PATH shim before the worktree is created.
pub(crate) fn attach_agent(
    ctx: &AttachContext,
    branch: &str,
    spec_entry: Option<&crate::specs::SpecEntry>,
    runtime_slot: u16,
    out: &mut dyn Output,
) -> Result<AttachedAgent, PawError> {
    let resolved = ctx.worker().resolve_for_launch(ctx.clis, ctx.repo_root)?;
    let profile = ctx.warnings.borrow_mut().admit(resolved, &mut *out);
    let wt = git::create_worktree(ctx.repo_root, branch, !ctx.no_rebase, ctx.placement)?;

    // Provision the worktree's runtime state — the declared env-file copies,
    // this agent's port block in a generated `.env.local`, and the consumer's
    // `on_create` hook. This runs here, after the worktree exists and before the
    // pane spec this function returns is ever launched, so the agent's CLI
    // observes a fully provisioned checkout on its first read. A no-op unless
    // `[worktree.env]` / `[worktree.ports]` / `[worktree.hooks]` is configured.
    let provisioned = crate::worktree_provision::provision_worktree(
        ctx.repo_root,
        &wt.path,
        branch,
        ctx.worktree_runtime,
        runtime_slot,
    )?;
    for warning in &provisioned.warnings {
        out.warn(&format!("warning: {branch}: {warning}"));
    }
    if let Some(summary) = provisioned.hook_summary() {
        out.line(&format!("  {branch}: {summary}"));
    }

    // Provision the selected packages — the helper the agent's boot block
    // invokes included — into this worktree's `.git-paw/skills/` (with the
    // `.git-paw/scripts/` compatibility copies), rendered for this agent and
    // sourced from the binary's embedded registry, then inject the same
    // packages' skill text into the managed block. A fresh worktree checkout
    // has none (the directories are gitignored).
    let broker_url = ctx.broker_config.url();
    let render_inputs = crate::skills::RenderInputs {
        branch,
        root: false,
        broker_url: &broker_url,
        project: ctx.project,
        gates: *ctx.gate_commands,
        backends: ctx.session_backends,
        family: profile.family(),
    };
    crate::init::provision_worktree_helpers(&wt.path, ctx.packages, &render_inputs)?;
    let rendered_skill = crate::skills::render_worktree_skills(ctx.packages, &render_inputs);
    let role_skill = render_role_skill(&ctx.worker(), ctx.repo_root, &render_inputs)?;

    let spec_content = spec_entry.map(|s| s.prompt.clone());
    let owned_files = spec_entry.and_then(|s| s.owned_files.clone());

    let assignment = crate::agents::WorktreeAssignment {
        branch: branch.to_string(),
        cli: ctx.agent_cli.to_string(),
        spec_content,
        owned_files,
        role_skill,
        skill_content: rendered_skill,
        skill_packages: ctx.packages.iter().map(|r| r.package).collect(),
        inter_agent_rules: ctx
            .inter_agent_rules_peers
            .map(|peers| crate::agents::build_inter_agent_rules(branch, peers)),
        ..Default::default()
    };
    crate::agents::setup_worktree_agents_md(ctx.repo_root, &wt.path, &assignment)?;

    if ctx.broker_config.enabled {
        let agent_id = crate::domain::BranchName::new(branch)
            .agent_id()
            .into_string();
        crate::agents::install_git_hooks(
            &wt.path,
            &ctx.broker_config.url(),
            &agent_id,
            branch,
            ctx.strict_guard,
        )?;
    }

    // Assign a fresh session id when this CLI resolves a `session_id_args`
    // template — generated (and thus persisted) before the CLI ever starts,
    // so recovery can resume it even if the pane dies moments later.
    let cli_session_id = if profile.session_id_args("").is_some() {
        Some(crate::random::generate_uuid_v4()?)
    } else {
        None
    };
    let session = cli_session_id
        .as_deref()
        .map_or(LaunchSession::None, LaunchSession::Assign);
    let cli_command = profile.launch_command(ctx.approval, session);

    let (prompt, entry_point) = compose_agent_launch(ctx, branch, spec_entry, &wt.path);

    Ok(AttachedAgent {
        rebase_skipped: wt.rebase_skipped.clone(),
        pane: crate::terminal::SurfaceSpec {
            label: branch.to_string(),
            owner: wt.path.clone(),
            launch_command: cli_command,
            ..Default::default()
        },
        prompt,
        entry_point,
        entry: WorktreeEntry {
            branch: branch.to_string(),
            worktree_path: crate::domain::WorktreePath::new(wt.path),
            cli: ctx.agent_cli.to_string(),
            profile: ctx.profile.map(str::to_string),
            branch_created: wt.branch_created,
            base_branch: created_branch_base(ctx.repo_root, wt.branch_created),
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: provisioned.runtime_slot,
            conversation_started: cli_session_id.as_ref().map(|_| false),
            cli_session_id,
            spec_id: spec_entry.map(|s| s.id.clone()),
        },
    })
}

/// The dry-run plan lines naming the exact command a worker pane would run
/// and, below it, the approval level and the flags that command carries for
/// it (see [`approval_line`]).
///
/// # Errors
///
/// Refuses an ambiguous PATH shim, exactly as the real launch would.
pub(crate) fn dry_run_launch_line(
    worker: &crate::worker::WorkerLaunch,
    clis: &std::collections::HashMap<String, config::CustomCli>,
    cwd: &Path,
    warnings: &mut LaunchWarnings,
    out: &mut dyn Output,
) -> Result<String, PawError> {
    let profile = dry_run_profile(worker, clis, cwd, warnings, out)?;
    let command = profile.launch_command(&worker.approval, LaunchSession::None);
    Ok(format!(
        "{}\n{}",
        runs_line(&command),
        approval_line(&profile, worker.approval)
    ))
}

/// A dry-run plan's `approval:` line: `level → flags`, from the same
/// resolution the pane command uses. Empty flags read as the CLI's default
/// permission mode, and flags from a `[clis.<id>].approval_args` override
/// name it.
pub(crate) fn approval_line(profile: &CliProfile, level: config::ApprovalLevel) -> String {
    let flags = profile.approval_flags(&level);
    let flags = if flags.trim().is_empty() {
        "no flags (the CLI's default permission mode)".to_string()
    } else {
        flags
    };
    let source = if profile.approval_overridden(&level) {
        format!(" ([clis.{}].approval_args)", profile.id())
    } else {
        String::new()
    };
    format!(
        "      approval: {} \u{2192} {flags}{source}",
        level.kebab_name()
    )
}

/// The command a dry-run `runs:` line shows for `worker`, without the prefix.
///
/// # Errors
///
/// As [`dry_run_launch_line`].
pub(crate) fn dry_run_launch_command(
    worker: &crate::worker::WorkerLaunch,
    clis: &std::collections::HashMap<String, config::CustomCli>,
    cwd: &Path,
    warnings: &mut LaunchWarnings,
    out: &mut dyn Output,
) -> Result<String, PawError> {
    dry_run_profile(worker, clis, cwd, warnings, out)
        .map(|profile| profile.launch_command(&worker.approval, LaunchSession::None))
}

/// The resolved, admitted CLI a dry run of `worker` shows, refusing exactly
/// where the real launch would.
fn dry_run_profile(
    worker: &crate::worker::WorkerLaunch,
    clis: &std::collections::HashMap<String, config::CustomCli>,
    cwd: &Path,
    warnings: &mut LaunchWarnings,
    out: &mut dyn Output,
) -> Result<CliProfile, PawError> {
    let resolved = worker.resolve_for_launch(clis, cwd)?;
    Ok(warnings.admit(resolved, out))
}

/// A dry-run plan's `runs:` line for `command`.
pub(crate) fn runs_line(command: &str) -> String {
    format!("      runs: {command}")
}

/// What a dry-run plan line shows a worker as: the CLI, or
/// `<profile> [<cli>]` for a worker launched with a profile.
pub(crate) fn worker_label(worker: &crate::worker::WorkerLaunch) -> String {
    match worker.profile_str() {
        Some(profile) => format!("{profile} [{}]", worker.cli),
        None => worker.cli.clone(),
    }
}

/// The worker profile's role skill, resolved through the skill resolver
/// against `repo_root` and rendered with the coordination skill's `inputs`;
/// `None` when the worker has no role skill.
///
/// # Errors
///
/// When the role skill does not resolve, naming the profile and the skill.
pub(crate) fn render_role_skill(
    worker: &crate::worker::WorkerLaunch,
    repo_root: &Path,
    inputs: &crate::skills::RenderInputs<'_>,
) -> Result<Option<crate::agents::RoleSkill>, PawError> {
    let Some(name) = worker.role_skill.as_deref() else {
        return Ok(None);
    };
    let template = crate::skills::resolve(name, repo_root).map_err(|e| {
        PawError::ConfigError(format!(
            "profile '{}' role skill '{name}' does not resolve: {e}",
            worker.profile_str().unwrap_or_default()
        ))
    })?;
    let content = crate::skills::render(
        &template,
        inputs.branch,
        inputs.broker_url,
        inputs.project,
        &inputs.gates,
        inputs.backends,
        inputs.family,
    );
    Ok(Some(crate::agents::RoleSkill {
        name: name.to_string(),
        content,
    }))
}

/// Builds one agent's first message and, when its spec format declares one,
/// the workflow entry point to submit after it.
///
/// Split out of [`attach_agent`] so the pure composition — boot block, task
/// prose, worktree rule — sits apart from the worktree/hook/pane side effects
/// around it, and so the supervisor and `add` paths cannot drift from it.
pub(crate) fn compose_agent_launch(
    ctx: &AttachContext,
    branch: &str,
    spec_entry: Option<&crate::specs::SpecEntry>,
    worktree_root: &Path,
) -> (String, Option<String>) {
    let boot_block = crate::skills::build_boot_block(
        branch,
        &ctx.broker_config.url(),
        &CliProfile::resolve(ctx.agent_cli, ctx.clis).with_profile_args(ctx.profile_args),
        ctx.mcp_attached,
    );
    let task_prompt = build_task_prompt(spec_entry);
    (
        compose_launch_prompt(Some(&boot_block), Some(&task_prompt.prose), worktree_root),
        task_prompt.entry_point,
    )
}

/// Gates a pane before boot-block injection via
/// [`tmux::gate_pane_for_injection`] and fails loudly when the pane is
/// blocked on an unanswered first-run acceptance dialog (GP-03b).
///
/// A [`tmux::ReadinessOutcome::DialogStuck`] pane SHALL NOT receive the boot
/// block on top of an unresolved dialog — a stuck pane is never reported a
/// healthy running agent — so this returns `Err` instead of injecting. Every
/// other outcome (`Ready` or `FellBack`) proceeds exactly as before; the
/// caller injects the prompt regardless.
///
/// `cli_id` is the CLI's identity (the `[clis.<name>]` key or a built-in /
/// pass-through name), which resolves the readiness markers; `cli_command` is
/// what the pane actually runs and is what a bare-shell relaunch types.
pub(crate) fn gate_pane_or_fail_on_dialog<S: std::hash::BuildHasher>(
    backend: &dyn crate::terminal::TerminalBackend,
    session_name: &SessionName,
    pane_index: usize,
    cli_id: &str,
    cli_command: &str,
    clis: &std::collections::HashMap<String, config::CustomCli, S>,
) -> Result<(), PawError> {
    dialog_stuck_result(
        &tmux::gate_pane_for_injection(
            backend,
            session_name,
            pane_index,
            cli_id,
            cli_command,
            clis,
        ),
        session_name,
        pane_index,
        cli_command,
    )
}

/// The pure decision behind [`gate_pane_or_fail_on_dialog`]: `Err` exactly
/// when `outcome` is [`tmux::ReadinessOutcome::DialogStuck`] or
/// [`tmux::ReadinessOutcome::Blocked`] (quoting the line), `Ok(())`
/// otherwise (`Ready` or `FellBack` proceed exactly as before). Split out so
/// the loud-failure wiring is unit-testable without a live tmux pane.
pub(crate) fn dialog_stuck_result(
    outcome: &tmux::ReadinessOutcome,
    session_name: &SessionName,
    pane_index: usize,
    cli_command: &str,
) -> Result<(), PawError> {
    if let tmux::ReadinessOutcome::Blocked(line) = outcome {
        return Err(PawError::TmuxError(format!(
            "pane {pane_index} ({cli_command}): the CLI reports it is unavailable: \"{line}\"; \
             attach with `tmux attach -t {session_name}` to see it, resolve it, then retry"
        )));
    }
    if matches!(outcome, tmux::ReadinessOutcome::DialogStuck) {
        return Err(PawError::TmuxError(format!(
            "pane {pane_index} ({cli_command}) is blocked on an unanswered first-run \
             acceptance dialog; attach with `tmux attach -t {session_name}` and resolve it \
             manually, then retry"
        )));
    }
    Ok(())
}

/// The permission mode a launched worker's ready screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchMode {
    /// The CLI's auto mode.
    Auto,
    /// Another mode, by the name an error line reports.
    Other(&'static str),
    /// No mode phrase on the screen.
    Unknown,
}

/// The launch's mode-check budget: `GIT_PAW_READINESS_TIMEOUT_MS` when set,
/// else [`MODE_CHECK_BUDGET_MS`].
pub(crate) fn mode_check_budget() -> std::time::Duration {
    std::time::Duration::from_millis(
        std::env::var("GIT_PAW_READINESS_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(MODE_CHECK_BUDGET_MS),
    )
}

/// The mode `screen` shows. The status line sits at the bottom, so the
/// last line naming a mode wins.
pub(crate) fn classify_launch_mode(
    screen: &str,
    markers: &crate::agent_cli::ModeMarkers,
) -> LaunchMode {
    screen
        .lines()
        .rev()
        .find_map(|line| {
            let line = line.to_lowercase();
            if line.contains(markers.auto) {
                return Some(LaunchMode::Auto);
            }
            markers
                .others
                .iter()
                .find(|m| line.contains(m.phrase))
                .map(|m| LaunchMode::Other(m.mode))
        })
        .unwrap_or(LaunchMode::Unknown)
}

/// Checks that each worker launched at `auto` actually started in its CLI's
/// auto mode. A CLI can start in another mode without saying so when auto
/// mode is unavailable to the account or model, and an unattended worker
/// then waits on every command.
///
/// Feed it each worker once its pane passed the readiness gate, then call
/// [`Self::finish`].
pub(crate) struct AutoModeCheck {
    /// When the launch's shared deadline started.
    started: std::time::Instant,
    /// How long after `started` the check keeps reading screens, across
    /// every worker of the launch together.
    budget: std::time::Duration,
    fell_back: Vec<(String, &'static str)>,
}

/// How long one launch reads its workers' screens for a mode, across all of
/// them at once. Long enough for a slow shell start-up and a first-run dialog
/// the readiness gate answers; `GIT_PAW_READINESS_TIMEOUT_MS` replaces it, as
/// it does the gate's own timeout.
pub(crate) const MODE_CHECK_BUDGET_MS: u64 = 20_000;

/// How often the check re-reads a screen that shows no mode yet.
const MODE_CHECK_POLL_MS: u64 = 150;

impl AutoModeCheck {
    /// A check whose shared deadline starts now and lasts
    /// [`mode_check_budget`].
    pub(crate) fn new() -> Self {
        Self::with_budget(mode_check_budget())
    }

    /// A check whose shared deadline starts now and lasts `budget`.
    pub(crate) fn with_budget(budget: std::time::Duration) -> Self {
        Self {
            started: std::time::Instant::now(),
            budget,
            fell_back: Vec::new(),
        }
    }

    /// [`Self::check_cli`] for `worker`, its CLI resolved against `clis`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn check<S: std::hash::BuildHasher>(
        &mut self,
        backend: &dyn crate::terminal::TerminalBackend,
        session_name: &SessionName,
        pane_index: usize,
        name: &str,
        worker: &crate::worker::WorkerLaunch,
        clis: &std::collections::HashMap<String, config::CustomCli, S>,
        out: &mut dyn Output,
    ) -> bool {
        self.check_cli(
            backend,
            session_name,
            pane_index,
            name,
            &CliProfile::resolve(&worker.cli, clis),
            worker.approval,
            out,
        )
    }

    /// Reads the mode of the worker `name` in `pane_index`, until the
    /// launch's shared deadline. Returns `false` when it started in another
    /// mode, so the caller sends it nothing. A worker not at `auto`, or whose
    /// CLI declares no mode phrases, is not checked; a screen showing no
    /// mode by the deadline warns and passes.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn check_cli(
        &mut self,
        backend: &dyn crate::terminal::TerminalBackend,
        session_name: &SessionName,
        pane_index: usize,
        name: &str,
        profile: &CliProfile,
        approval: config::ApprovalLevel,
        out: &mut dyn Output,
    ) -> bool {
        if approval != config::ApprovalLevel::Auto {
            return true;
        }
        let Some(markers) = profile.mode_markers() else {
            return true;
        };
        let surface = backend.surface_at(session_name, pane_index);
        let poll = std::time::Duration::from_millis(MODE_CHECK_POLL_MS);
        let mode = loop {
            let screen = backend.capture_tail(&surface).unwrap_or_default();
            let mode = classify_launch_mode(&screen, markers);
            let left = self.budget.saturating_sub(self.started.elapsed());
            if mode != LaunchMode::Unknown || left.is_zero() {
                break mode;
            }
            std::thread::sleep(poll.min(left));
        };
        match mode {
            LaunchMode::Auto => true,
            LaunchMode::Other(got) => {
                self.fell_back.push((name.to_string(), got));
                false
            }
            LaunchMode::Unknown => {
                out.warn(&format!(
                    "warning: could not check that '{name}' started in auto mode: no mode \
                     showed on its screen before the launch deadline"
                ));
                true
            }
        }
    }

    /// `Err` naming every worker that started in another mode, and the
    /// settings that fix it.
    pub(crate) fn finish(self) -> Result<(), PawError> {
        if self.fell_back.is_empty() {
            return Ok(());
        }
        let workers = self
            .fell_back
            .iter()
            .map(|(name, mode)| format!("'{name}' started in {mode} mode"))
            .collect::<Vec<_>>()
            .join(", ");
        Err(PawError::SessionError(format!(
            "auto mode is unavailable: {workers} instead of auto mode, so every command \
             would wait for approval. Set `[workers] approval = \"accept-edits\"` or \
             `\"manual\"` (or the worker profile's `approval`), or enable auto mode for your \
             account or model (check the `disableAutoMode` setting), then re-run."
        )))
    }

    /// [`Self::finish`] for `git paw start`: on failure stops the session
    /// the launch created.
    pub(crate) fn finish_start(
        self,
        backend: &dyn crate::terminal::TerminalBackend,
        store: &crate::session::store::SessionStore,
        repo_root: &Path,
        session_name: &SessionName,
        out: &mut dyn Output,
    ) -> Result<(), PawError> {
        self.finish().inspect_err(|_| {
            stop_launched_session(backend, store, repo_root, session_name, out);
        })
    }
}

/// Stops a session the failing launch created, as `git paw stop` would:
/// closes it, drops its boot block from `AGENTS.md`, records it stopped and
/// revokes any drive-loop binding. Best-effort: the launch is already failing.
pub(crate) fn stop_launched_session(
    backend: &dyn crate::terminal::TerminalBackend,
    store: &crate::session::store::SessionStore,
    repo_root: &Path,
    session_name: &SessionName,
    out: &mut dyn Output,
) {
    if let Err(e) = backend.close_session(session_name) {
        out.warn(&format!(
            "warning: could not stop session '{session_name}': {e}"
        ));
    }
    let _ = crate::agents::remove_session_boot_block(repo_root);
    if let Err(e) = store.update(session_name, |s| {
        s.status = SessionStatus::Stopped;
        Ok(())
    }) {
        out.warn(&format!(
            "warning: could not record session '{session_name}' as stopped: {e}"
        ));
    }
    crate::supervisor::loop_binding::revoke(repo_root);
}

/// The session broker a rolled-back agent is withdrawn from: its URL and
/// the session's authority credential.
pub(crate) struct AddedAgentBroker<'a> {
    /// The broker's URL.
    pub(crate) url: String,
    /// The session's authority credential, if it has one.
    pub(crate) authority: Option<&'a str>,
}

/// Removes the agent a failing `git paw add` added, leaving the session and
/// its other agents running: withdraws its worktree from `broker`, closes
/// the agent's surface, re-flows the grid to `grid` (the agents before the
/// add) and drops its session entry. Its worktree is kept, so a re-run
/// reuses it. Best-effort: the add is already failing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn remove_added_agent(
    backend: &dyn crate::terminal::TerminalBackend,
    store: &crate::session::store::SessionStore,
    repo_root: &Path,
    session_name: &SessionName,
    branch: &str,
    worktree_path: &Path,
    grid: &crate::terminal::GridGeometry,
    broker: Option<&AddedAgentBroker<'_>>,
    out: &mut dyn Output,
) {
    if let Some(broker) = broker
        && let Err(e) = crate::broker::client::BrokerClient::new(broker.url.clone())
            .unwatch(worktree_path, broker.authority)
    {
        out.warn(&format!(
            "warning: could not withdraw '{branch}' from the broker: {e}"
        ));
    }
    match backend.surface_owned_by(session_name, worktree_path) {
        Ok(Some(surface)) => {
            if let Err(e) = backend.kill(&surface) {
                out.warn(&format!("warning: could not close '{branch}': {e}"));
            }
        }
        Ok(None) => {}
        Err(e) => out.warn(&format!("warning: could not find '{branch}': {e}")),
    }
    if grid.agent_count > 0 {
        let _ = backend.reflow_rows(session_name, grid);
        let _ = backend.layout(session_name, grid);
    }
    if let Err(e) = store.update_then(
        session_name,
        |s| {
            s.worktrees.retain(|w| w.branch != branch);
            Ok(())
        },
        |saved| {
            write_repo_discovery_file(
                repo_root,
                &saved.session_name,
                &saved.worktrees,
                grid.first_agent,
                out,
            );
        },
    ) {
        out.warn(&format!(
            "warning: could not drop '{branch}' from the session record: {e}"
        ));
    }
}

/// Records `started` as the `conversation_started` marker of each worker in
/// `branches` that has a session id (`session-state`, "Worktree entry
/// records whether its conversation started"), `Some(true)` once git-paw
/// submitted its first prompt.
///
/// Best-effort: the marker is a hint recovery falls back on, so a store
/// failure warns instead of failing the launch that already ran.
pub(crate) fn record_conversation_marker(
    session_name: &SessionName,
    branches: &[&str],
    started: Option<bool>,
    out: &mut dyn Output,
) {
    if branches.is_empty() {
        return;
    }
    let result = crate::session::store::SessionStore::open().and_then(|store| {
        store.update(session_name, |s| {
            set_conversation_marker(s, branches, started);
            Ok(())
        })
    });
    if let Err(e) = result {
        out.warn(&format!(
            "warning: could not record that the first prompt was submitted: {e}"
        ));
    }
}

/// Sets the `conversation_started` marker of every entry of `branches` that
/// has a session id to `started`.
pub(crate) fn set_conversation_marker(
    session: &mut crate::session::Session,
    branches: &[&str],
    started: Option<bool>,
) {
    for wt in &mut session.worktrees {
        if wt.cli_session_id.is_some() && branches.contains(&wt.branch.as_str()) {
            wt.conversation_started = started;
        }
    }
}

/// Inject and submit an initial prompt into an agent surface through the
/// terminal port.
///
/// The boot block is injected literally, then — after `delay_ms` for a
/// paste-aware CLI to settle the (often large) paste — a separate `Enter`
/// submits it. Splitting the inject from the submit (rather than a
/// same-call trailing `Enter`) is what reliably submits a large paste
/// across CLIs (W15-1). `delay_ms` is resolved per-CLI from config so this
/// path carries no CLI-specific assumptions. Failures are swallowed —
/// best-effort by design.
pub(crate) fn submit_prompt_to_pane(
    backend: &dyn crate::terminal::TerminalBackend,
    session_name: &SessionName,
    pane_idx: usize,
    prompt: &str,
    delay_ms: u64,
) {
    let surface = backend.surface_at(session_name, pane_idx);
    // 1. Inject the boot block literally (no Enter yet).
    let _ = backend.send_text(&surface, prompt);
    // 2. Let a paste-aware CLI settle the paste before we submit. The test
    //    suite shortens it through GIT_PAW_SUBMIT_DELAY_MS: its stand-in CLIs
    //    need no settling, and every launched pane otherwise pays it in turn.
    let delay_ms = std::env::var("GIT_PAW_SUBMIT_DELAY_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(delay_ms);
    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
    // 3. Submit with a separate Enter.
    let _ = backend.send_key(&surface, crate::terminal::Key::Enter);
}

/// Writes the per-repo discovery file (`<repo>/.git-paw/sessions/<name>.json`)
/// the bundled `sweep.sh` helper reads (capability `session-json-location`).
///
/// Builds the sweep.sh-compatible agent roster from the launched worktrees:
/// each entry carries the broker agent id (`branch_id`), worktree path, CLI,
/// and the tmux `pane_index`. `pane_offset` is the index of the first coding
/// agent pane, answered by the session's
/// [`SessionLayout`](crate::surface::SessionLayout). No orchestrator entry
/// is written: the orchestrator runs outside the session, so no pane is its
/// own. Best-effort: a write failure is surfaced as a warning and does not
/// abort the launch, since the global receipt remains the source of truth.
pub(crate) fn write_repo_discovery_file(
    repo_root: &Path,
    session_name: &SessionName,
    worktrees: &[WorktreeEntry],
    pane_offset: usize,
    out: &mut dyn Output,
) {
    let agents = worktrees
        .iter()
        .enumerate()
        .map(|(idx, wt)| session::RepoAgentEntry {
            branch_id: crate::domain::BranchName::new(&wt.branch)
                .agent_id()
                .into_string(),
            worktree_path: wt.worktree_path.as_path().to_path_buf(),
            cli: wt.cli.clone(),
            pane_index: pane_offset + idx,
        })
        .collect();
    write_repo_discovery_file_with_agents(repo_root, session_name, agents, out);
}

/// [`write_repo_discovery_file`] for a caller that has already resolved each
/// agent's pane index.
///
/// The offset form above assumes agents occupy a contiguous run of panes
/// starting at `pane_offset` — true of every path that BUILDS the layout.
/// Restart-from-pause does not build it: it splits a new dashboard pane into a
/// live session at whatever index tmux assigns, so the agent indices are read
/// back from the running session instead of derived. Best-effort, like the
/// offset form: a write failure is a warning, not a launch failure.
pub(crate) fn write_repo_discovery_file_with_agents(
    repo_root: &Path,
    session_name: &SessionName,
    agents: Vec<session::RepoAgentEntry>,
    out: &mut dyn Output,
) {
    let file = session::RepoSessionFile {
        schema_version: session::REPO_SESSION_SCHEMA_VERSION,
        session_name: session_name.to_string(),
        agents,
        orchestrator: None,
    };
    if let Err(e) = session::write_repo_session_file(repo_root, &file) {
        out.warn(&format!(
            "warning: failed to write per-repo session discovery file: {e}"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_cli::CliFamily;

    const UNSANDBOXED: &str = "runs at full-auto with no declared sandbox";

    /// One dry-run launch of two `claude` workers at full-auto, captured.
    fn captured_dry_run() -> crate::commands::CaptureOutput {
        let mut out = crate::commands::CaptureOutput::default();
        let mut warnings = LaunchWarnings::default();
        let clis = std::collections::HashMap::new();
        for _ in 0..2 {
            dry_run_launch_line(
                &crate::worker::WorkerLaunch::plain("claude", config::ApprovalLevel::FullAuto),
                &clis,
                Path::new("/"),
                &mut warnings,
                &mut out,
            )
            .expect("dry-run line");
        }
        out
    }

    /// Spec scenario "An unsandboxed full-auto launch warns once per launch
    /// through the sink".
    /// The dashboard needs the broker: `--dashboard` without one is refused,
    /// a config-enabled dashboard is dropped silently without one, and with
    /// the broker either the flag or the config turns it on.
    #[test]
    fn a_launch_has_a_dashboard_only_with_the_broker() {
        let config = |toml: &str| {
            crate::config::wire::test_support::parse_config(toml).expect("parse config")
        };
        let plain = config("");
        let enabled = config("[dashboard]\nenabled = true\n");
        assert!(launch_has_dashboard(true, &plain, false).is_err());
        assert!(!launch_has_dashboard(false, &enabled, false).unwrap());
        assert!(!launch_has_dashboard(false, &plain, true).unwrap());
        assert!(launch_has_dashboard(true, &plain, true).unwrap());
        assert!(launch_has_dashboard(false, &enabled, true).unwrap());
    }

    #[test]
    fn an_unsandboxed_full_auto_launch_warns_once_through_the_sink() {
        let out = captured_dry_run();
        let warned = out.warnings.iter().filter(|w| w.contains(UNSANDBOXED));
        assert_eq!(warned.count(), 1, "{:?}", out.warnings);
    }

    /// Spec scenario "An earlier CLI's warning survives a later refusal": the
    /// first CLI's warning is emitted as it resolves, before the second CLI is
    /// refused.
    #[test]
    fn an_earlier_cli_warning_survives_a_later_refusal() {
        let mut out = crate::commands::CaptureOutput::default();
        let mut warnings = LaunchWarnings::default();
        let mut clis = std::collections::HashMap::new();
        clis.insert(
            "codex".to_string(),
            config::CustomCli {
                command: "codex".to_string(),
                sandbox: Some("native".to_string()),
                ..config::CustomCli::default()
            },
        );
        let lines: Result<Vec<_>, _> = ["claude", "codex"]
            .iter()
            .map(|cli| {
                dry_run_launch_line(
                    &crate::worker::WorkerLaunch::plain(cli, config::ApprovalLevel::FullAuto),
                    &clis,
                    Path::new("/"),
                    &mut warnings,
                    &mut out,
                )
            })
            .collect();
        let err = lines.expect_err("codex at full-auto under a native sandbox is refused");
        let msg = err.to_string();
        assert!(msg.contains("codex") && msg.contains("full-auto"), "{msg}");
        assert_eq!(
            out.warnings
                .iter()
                .filter(|w| w.contains(UNSANDBOXED))
                .count(),
            1,
            "{:?}",
            out.warnings
        );
    }

    /// Spec scenario "Two launches in one process each warn".
    #[test]
    fn two_launches_in_one_process_each_warn() {
        for _ in 0..2 {
            let out = captured_dry_run();
            assert_eq!(
                out.warnings
                    .iter()
                    .filter(|w| w.contains(UNSANDBOXED))
                    .count(),
                1
            );
        }
    }

    /// Spec scenario "A captured launch does not write the warning to stderr":
    /// re-runs [`captured_dry_run`] in a child test process with output
    /// uncaptured and checks the child's stderr.
    #[test]
    fn a_captured_launch_does_not_write_the_warning_to_stderr() {
        const CHILD: &str = "GIT_PAW_CAPTURED_LAUNCH_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let out = captured_dry_run();
            assert!(out.warnings.iter().any(|w| w.contains(UNSANDBOXED)));
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "commands::launch::tests::a_captured_launch_does_not_write_the_warning_to_stderr",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains(UNSANDBOXED), "{stderr}");
    }

    // Byte-identical safety net (D1 / task 1.3): each per-backend boot-prompt
    // framing sentence, relocated from a compiled match arm into its own
    // asset, must render exactly as before.
    #[test]
    fn build_task_prompt_per_backend_is_byte_identical_to_ground_truth() {
        use crate::specs::{SpecBackendKind, SpecEntry};
        let mk = |backend: SpecBackendKind| SpecEntry {
            id: "my-change".to_string(),
            backend,
            branch: "feat/my-change".to_string(),
            cli: None,
            profile: None,
            prompt: String::new(),
            owned_files: None,
            ..crate::specs::test_support::spec_entry()
        };
        let openspec = build_task_prompt(Some(&mk(SpecBackendKind::OpenSpec)));
        assert_eq!(
            openspec.prose,
            "Read .git-paw/AGENTS.local.md first — it carries your assignment and \
             coordination rules. Your workflow command follows as the next message; run it \
             once you have read the sidecar."
        );
        assert_eq!(
            openspec.entry_point.as_deref(),
            Some("/opsx:apply my-change")
        );
        assert_eq!(
            build_task_prompt(Some(&mk(SpecBackendKind::Markdown))).prose,
            "Begin your assigned task. Read .git-paw/AGENTS.local.md first — it carries the \
             project rules and your full spec, embedded inline. The spec file is the whole \
             contract; there is no other artifact directory to read."
        );
        assert_eq!(
            build_task_prompt(Some(&mk(SpecBackendKind::SpecKit))).prose,
            "Begin your assigned task. Read .git-paw/AGENTS.local.md first — it already \
             carries the project rules and your full Spec Kit assignment (feature \
             spec, implementation plan, and task phase) embedded inline; no other \
             artifact directory is needed to start."
        );
        assert_eq!(
            build_task_prompt(Some(&mk(SpecBackendKind::Superpowers))).prose,
            "Begin your assigned task. Read .git-paw/AGENTS.local.md first — it carries the \
             project rules and your full superpowers plan (goal, tasks, exact file \
             paths, and per-step verification commands). Work the steps in order and \
             flip `- [ ]` to `- [x]` in the plan as each one lands."
        );
    }

    /// Maps to `supervisor-launch` scenario "Launch flow sends one Enter per
    /// submitted line": only a backend with an apply workflow declares an
    /// entry point, so only its pane is ever typed into twice.
    #[test]
    fn only_the_openspec_backend_declares_an_entry_point() {
        use crate::specs::{SpecBackendKind, SpecEntry};
        let mk = |backend: SpecBackendKind| SpecEntry {
            id: "my-change".to_string(),
            backend,
            branch: "feat/my-change".to_string(),
            cli: None,
            profile: None,
            prompt: String::new(),
            owned_files: None,
            ..crate::specs::test_support::spec_entry()
        };
        for backend in [
            SpecBackendKind::Markdown,
            SpecBackendKind::SpecKit,
            SpecBackendKind::Superpowers,
        ] {
            assert_eq!(
                build_task_prompt(Some(&mk(backend))).entry_point,
                None,
                "{backend:?} has no apply workflow and must declare no entry point"
            );
        }
        assert_eq!(
            build_task_prompt(None).entry_point,
            None,
            "an agent with no spec has no workflow to enter"
        );
    }

    // -----------------------------------------------------------------------
    // compose_launch_prompt — the single composition every injecting launch
    // path goes through (`boot-block`, "Launch prompts name the agent's
    // worktree root")
    // -----------------------------------------------------------------------

    fn worktree_root() -> std::path::PathBuf {
        std::path::PathBuf::from("/repo/.git-paw/worktrees/feat-x")
    }

    /// Maps to `supervisor-launch` scenario "The composed prompt ends with
    /// the worktree rule".
    #[test]
    fn composed_prompt_is_boot_then_prose_then_the_rule_on_blank_lines() {
        let composed = compose_launch_prompt(Some("BOOT"), Some("PROSE"), &worktree_root());
        let (head, rule) = composed
            .split_once("\n\nYour worktree root is ")
            .expect("the rule is the last blank-line-separated part; got:\n{composed}");
        assert_eq!(head, "BOOT\n\nPROSE");
        assert!(
            rule.starts_with("/repo/.git-paw/worktrees/feat-x."),
            "the rule names the agent's absolute worktree root; got: {rule}"
        );
    }

    /// Maps to `boot-block` scenario "A child worktree's prompt names its
    /// absolute root": the rule states the confinement, including `../`.
    #[test]
    fn the_worktree_rule_forbids_climbing_out_of_the_root() {
        let composed = compose_launch_prompt(None, Some("PROSE"), &worktree_root());
        assert!(
            composed.contains("/repo/.git-paw/worktrees/feat-x"),
            "got:\n{composed}"
        );
        assert!(composed.contains("../"), "got:\n{composed}");
        assert!(
            composed.ends_with(')') || composed.ends_with('.'),
            "the rule is last, so the prompt ends with its final sentence; got:\n{composed}"
        );
    }

    /// Maps to `boot-block` scenario "Boot block pre-filled without Enter":
    /// the bare pre-fill has no task prose, so the rule follows the boot
    /// block directly — with no empty paragraph where the prose would be.
    #[test]
    fn the_bare_pre_fill_joins_boot_block_straight_to_the_rule() {
        let composed = compose_launch_prompt(Some("BOOT"), None, &worktree_root());
        assert!(
            composed.starts_with("BOOT\n\nYour worktree root is "),
            "got:\n{composed}"
        );
        assert!(
            !composed.contains("\n\n\n"),
            "no blank part may be joined in; got:\n{composed}"
        );
    }

    /// A broker-less spec-driven launch injects no boot block; the prose and
    /// the rule still compose cleanly.
    #[test]
    fn a_missing_boot_block_leaves_prose_then_rule() {
        let composed = compose_launch_prompt(None, Some("PROSE"), &worktree_root());
        assert!(
            composed.starts_with("PROSE\n\nYour worktree root is "),
            "got:\n{composed}"
        );
    }

    /// GP-03b: a pane stuck on an unanswered dialog fails the launch loudly
    /// (`Err`) instead of proceeding to inject the boot block; every other
    /// outcome proceeds exactly as before.
    #[test]
    fn dialog_stuck_result_fails_loudly_only_for_dialog_stuck() {
        let err = dialog_stuck_result(
            &crate::tmux::ReadinessOutcome::DialogStuck,
            &crate::domain::SessionName::from_recorded("paw-proj".to_string()),
            2,
            "claude --dangerously-skip-permissions",
        )
        .unwrap_err();
        let message = err.to_string();
        assert!(message.contains("pane 2"));
        assert!(message.contains("acceptance dialog"));
        assert!(message.contains("paw-proj"));

        assert!(
            dialog_stuck_result(
                &crate::tmux::ReadinessOutcome::Ready,
                &crate::domain::SessionName::from_recorded("paw-proj".to_string()),
                2,
                "claude"
            )
            .is_ok()
        );
        assert!(
            dialog_stuck_result(
                &crate::tmux::ReadinessOutcome::FellBack,
                &crate::domain::SessionName::from_recorded("paw-proj".to_string()),
                2,
                "claude"
            )
            .is_ok()
        );
    }

    // -----------------------------------------------------------------------
    // build_task_prompt — pure helper that constructs the per-agent task
    // prompt appended to the supervisor-mode boot block. Replaces the old
    // first-line-of-spec-body truncation (MILESTONE drift item 29).
    // -----------------------------------------------------------------------

    fn make_spec_entry(id: &str, prompt_body: &str) -> crate::specs::SpecEntry {
        // Default to the `Markdown` backend so the regression tests
        // (`task_prompt_with_spec_points_at_sidecar`,
        // `task_prompt_does_not_include_spec_body_first_line`) keep exercising
        // the sidecar-pointer branch of `build_task_prompt`.
        // Tests that want the OpenSpec branch construct a `SpecEntry`
        // literal directly with `backend = SpecBackendKind::OpenSpec`.
        crate::specs::SpecEntry {
            id: id.to_string(),
            backend: crate::specs::SpecBackendKind::Markdown,
            branch: format!("feat/{id}"),
            cli: None,
            profile: None,
            prompt: prompt_body.to_string(),
            owned_files: None,
            ..crate::specs::test_support::spec_entry()
        }
    }

    #[test]
    fn task_prompt_with_spec_points_at_sidecar() {
        let entry = make_spec_entry("my-change", "## 1. First section\n\nbody body body");
        let prompt = build_task_prompt(Some(&entry)).prose;
        assert!(
            prompt.contains(crate::agents::SIDECAR_REL_PATH),
            "spec-derived task prompt should point at the sidecar, got: {prompt}"
        );
    }

    #[test]
    fn task_prompt_without_spec_points_at_sidecar() {
        let prompt = build_task_prompt(None).prose;
        assert_eq!(
            prompt,
            "Read .git-paw/AGENTS.local.md first for your assignment, then begin your assigned task.",
            "no-spec task prompt should point at the sidecar verbatim"
        );
    }

    /// Maps to `supervisor-launch` scenario "`OpenSpec` task prompt declares
    /// opsx:apply as its entry point".
    ///
    /// OVERRIDE (launch-prompt-entry-point): this test previously required
    /// the prose to CONTAIN `/opsx:apply <id>`. A Haiku worker narrated that
    /// embedded command instead of running it (GP-54), so the command moved
    /// out of the prose entirely and became the declared entry point the
    /// launch submits as its own composer line. The prose must now be free of
    /// it — a command still in the sentence is a command that can be
    /// described rather than invoked.
    #[test]
    fn task_prompt_openspec_backend_declares_opsx_apply_outside_the_prose() {
        let entry = crate::specs::SpecEntry {
            id: "my-change".to_string(),
            backend: crate::specs::SpecBackendKind::OpenSpec,
            branch: "feat/my-change".to_string(),
            cli: None,
            profile: None,
            prompt: String::new(),
            owned_files: None,
            ..crate::specs::test_support::spec_entry()
        };
        let task_prompt = build_task_prompt(Some(&entry));
        let prose = &task_prompt.prose;
        assert!(
            prose.contains(crate::agents::SIDECAR_REL_PATH),
            "OpenSpec branch must point the agent at the sidecar, got: {prose}"
        );
        assert!(
            !prose.contains("/opsx:apply"),
            "the command must not be embedded in the prose, got: {prose}"
        );
        assert!(
            !prose.contains("openspec/changes/"),
            "OpenSpec branch must suppress the openspec/changes/ path prose, got: {prose}"
        );
        assert_eq!(
            task_prompt.entry_point.as_deref(),
            Some("/opsx:apply my-change"),
            "the command is declared as the entry point instead"
        );
    }

    /// Maps to `core-lang-agnostic` scenario "Markdown task prompt does not
    /// reference the `OpenSpec` artifacts path".
    #[test]
    fn task_prompt_markdown_backend_uses_sidecar_pointer() {
        let entry = crate::specs::SpecEntry {
            id: "my-feature".to_string(),
            backend: crate::specs::SpecBackendKind::Markdown,
            branch: "feat/my-feature".to_string(),
            cli: None,
            profile: None,
            prompt: String::new(),
            owned_files: None,
            ..crate::specs::test_support::spec_entry()
        };
        let task_prompt = build_task_prompt(Some(&entry));
        let prompt = &task_prompt.prose;
        assert!(
            prompt.contains(crate::agents::SIDECAR_REL_PATH),
            "Markdown-backed task prompt should point at the sidecar, got: {prompt}"
        );
        assert!(
            !prompt.contains("openspec/changes/"),
            "a Markdown spec has no OpenSpec artifacts directory, got: {prompt}"
        );
        assert!(
            prompt.contains("whole contract"),
            "the prompt states the spec file is the whole contract, got: {prompt}"
        );
        assert!(
            !prompt.contains("/opsx:apply"),
            "Markdown branch must NOT invoke the OpenSpec slash command, got: {prompt}"
        );
        assert_eq!(
            task_prompt.entry_point, None,
            "Markdown has no apply workflow to enter"
        );
    }

    #[test]
    fn task_prompt_without_spec_points_at_sidecar_verbatim() {
        // Regression: the `None` branch must produce the exact sidecar-pointer
        // fallback string byte-for-byte, even after the per-backend dispatch.
        let task_prompt = build_task_prompt(None);
        assert_eq!(
            task_prompt.prose,
            "Read .git-paw/AGENTS.local.md first for your assignment, then begin your assigned task.",
            "no-spec task prompt should be the sidecar-pointer fallback verbatim"
        );
        assert_eq!(task_prompt.entry_point, None);
    }

    #[test]
    fn task_prompt_does_not_include_spec_body_first_line() {
        // Regression test for the original bug: the task prompt used to be
        // `spec_entry.prompt.lines().next()`, which produced exactly this
        // truncated heading. The fix replaces it with an AGENTS.md pointer
        // that does NOT contain the heading.
        let entry = make_spec_entry(
            "prompt-submit-fix",
            "## 1. Code fix in cmd_supervisor\n\n- [ ] 1.1 Add a constant.\n",
        );
        let prompt = build_task_prompt(Some(&entry)).prose;
        assert!(
            !prompt.contains("## 1. Code fix in cmd_supervisor"),
            "task prompt MUST NOT include the spec body's first heading in raw form, got: {prompt}"
        );
        // The body should not leak in either.
        assert!(
            !prompt.contains("- [ ] 1.1"),
            "task prompt MUST NOT include spec body content, got: {prompt}"
        );
    }

    /// Standing guard (spec-traceability-audit C3): every `build_task_prompt`
    /// arm — including `Superpowers`, which lacked a dedicated test — points the
    /// agent at the gitignored sidecar, since the CLIs no longer auto-load it.
    #[test]
    fn every_build_task_prompt_arm_points_at_the_sidecar() {
        use crate::agents::SIDECAR_REL_PATH;
        use crate::specs::{SpecBackendKind, SpecEntry};
        // Driven off `SpecBackendKind::ALL`, not a hand-written list: a new
        // variant must be covered here, not silently skipped.
        for backend in SpecBackendKind::ALL {
            let entry = SpecEntry {
                id: "x".to_string(),
                backend,
                branch: "feat/x".to_string(),
                cli: None,
                profile: None,
                prompt: String::new(),
                owned_files: None,
                ..crate::specs::test_support::spec_entry()
            };
            let prompt = build_task_prompt(Some(&entry)).prose;
            assert!(
                prompt.contains(SIDECAR_REL_PATH),
                "spec-backed arm must point at the sidecar, got: {prompt}"
            );
        }
        assert!(
            build_task_prompt(None).prose.contains(SIDECAR_REL_PATH),
            "no-spec arm must point at the sidecar"
        );
    }

    // Maps to scenario "Spec-derived task prompt points at the sidecar" —
    // fixes the named-test coverage gap from boot-prompt-full-body.
    // (test-coverage-v0-5-0 task 2.1)
    #[test]
    fn build_task_prompt_spec_entry_contains_sidecar() {
        let entry = make_spec_entry("governance-config", "## 1. Struct definitions\n\nBody.");
        let prompt = build_task_prompt(Some(&entry)).prose;
        assert!(
            prompt.contains(crate::agents::SIDECAR_REL_PATH),
            "spec-derived prompt should point at the sidecar, got: {prompt}"
        );
        assert!(
            !prompt.contains("## 1. Struct definitions"),
            "spec body's first heading MUST NOT leak into the prompt, got: {prompt}"
        );
    }

    /// Maps to `core-lang-agnostic` scenario "No non-OpenSpec task prompt
    /// names the `OpenSpec` artifacts path".
    #[test]
    fn no_non_openspec_task_prompt_names_the_openspec_artifacts_path() {
        use crate::specs::{SpecBackendKind, SpecEntry};
        for backend in SpecBackendKind::ALL {
            if backend.backend().uses_opsx_workflow() {
                continue;
            }
            let entry = SpecEntry {
                id: "some-spec".to_string(),
                backend,
                branch: "feat/some-spec".to_string(),
                cli: None,
                profile: None,
                prompt: String::new(),
                owned_files: None,
                ..crate::specs::test_support::spec_entry()
            };
            let prompt = build_task_prompt(Some(&entry)).prose;
            assert!(
                !prompt.contains("openspec/changes/"),
                "{backend:?} task prompt names openspec/changes/: {prompt}"
            );
        }
    }

    // Maps to `core-lang-agnostic` scenario "Spec Kit task prompt does not
    // reference the OpenSpec artifacts path".
    #[test]
    fn build_task_prompt_speckit_does_not_reference_openspec_changes_path() {
        use crate::specs::{SpecBackendKind, SpecEntry};
        let entry = SpecEntry {
            id: "user-auth-T009".to_string(),
            backend: SpecBackendKind::SpecKit,
            branch: "task/x".to_string(),
            cli: None,
            profile: None,
            prompt: String::new(),
            owned_files: None,
            ..crate::specs::test_support::spec_entry()
        };
        let prompt = build_task_prompt(Some(&entry)).prose;
        assert!(
            prompt.contains(crate::agents::SIDECAR_REL_PATH),
            "Spec Kit task prompt should still point at the sidecar, got: {prompt}"
        );
        assert!(
            !prompt.contains("openspec/changes/"),
            "Spec Kit task prompt must not direct the worker to the nonexistent \
             openspec/changes/ path, got: {prompt}"
        );
    }

    // Maps to boot-block scenario `No boot block is built for a supervisor
    // identity`. The only boot-block entry point a launch has is the
    // coding-agent one, which slugifies its argument — so even a branch
    // literally named `supervisor` boots as `agent-supervisor` and is never
    // handed the orchestrator's reserved id.
    #[test]
    fn no_boot_block_is_built_with_the_supervisor_identity() {
        let broker_url = "http://127.0.0.1:9119";
        for mcp_capable in [false, true] {
            let block = crate::skills::build_boot_block(
                "supervisor",
                broker_url,
                &CliProfile::for_family(if mcp_capable {
                    CliFamily::Claude
                } else {
                    CliFamily::Generic
                }),
                mcp_capable,
            );
            assert!(
                !block.contains("--agent supervisor "),
                "no boot block may publish as the reserved id; got:\n{block}"
            );
        }
        let helper_form = crate::skills::build_boot_block(
            "supervisor",
            broker_url,
            &CliProfile::for_family(CliFamily::Generic),
            false,
        );
        assert!(
            helper_form
                .contains(".git-paw/skills/coordination/scripts/broker.sh --agent agent-supervisor status booting"),
            "a branch named supervisor boots under its slugified id; got:\n{helper_form}"
        );
    }

    // Maps to scenario `Boot block withheld until the pane is CLI-ready` from
    // session-orchestration-robustness (G1). The blind pre-`send-keys`
    // fixed sleep was replaced by the launch-readiness gate: `supervisor`
    // MUST gate every prompt-bearing pane via `tmux::gate_pane_for_injection`
    // before injecting its boot block, rather than relying on a wall-clock
    // sleep that the v0.8.0 dogfood proved racy.
    #[test]
    fn supervisor_launch_gates_injection_on_readiness() {
        let src = include_str!("supervisor.rs");
        let cmd_start = src
            .find("pub fn supervisor(")
            .expect("supervisor signature present");
        let body_start = src[cmd_start..]
            .find('{')
            .map(|o| cmd_start + o)
            .expect("opening brace");
        let mut depth: i32 = 0;
        let mut end = body_start;
        for (i, ch) in src[body_start..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = body_start + i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = &src[body_start..end];

        let gate_idx = body.find("gate_pane_for_injection").expect(
            "cmd_supervisor must gate boot-block injection on CLI readiness \
             (tmux::gate_pane_for_injection) instead of a blind fixed sleep",
        );
        let submit_idx = body
            .find("submit_prompt_to_pane")
            .expect("cmd_supervisor must still inject the boot block via submit_prompt_to_pane");
        assert!(
            gate_idx < submit_idx,
            "the readiness gate must run BEFORE the first boot-block injection"
        );
        assert!(
            !body.contains("from_secs(2)"),
            "the blind 2s pre-injection sleep must be gone (replaced by the readiness gate)"
        );
    }

    // Maps to scenario "build_task_prompt is a pure function" — pairs a
    // determinism assertion with a static-source check that the function body
    // contains no filesystem / process IO calls. (test-coverage-v0-5-0 task 2.2)
    #[test]
    fn build_task_prompt_is_deterministic_and_io_free() {
        let entry = make_spec_entry("governance-config", "## body\n\nmore body");
        let a = build_task_prompt(Some(&entry));
        let b = build_task_prompt(Some(&entry));
        assert_eq!(a, b, "must be deterministic");

        let src = include_str!("launch.rs");
        let needle = "pub(crate) fn build_task_prompt";
        let start = src.find(needle).unwrap_or_else(|| {
            panic!("build_task_prompt signature not found in commands/launch.rs")
        });
        let body_start = src[start..].find('{').map_or_else(
            || panic!("opening brace not found after signature"),
            |o| start + o,
        );
        // Walk braces to find the matching closing brace.
        let mut depth: i32 = 0;
        let mut end = body_start;
        for (i, ch) in src[body_start..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = body_start + i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        assert!(end > body_start, "did not find closing brace");
        let body = &src[body_start..end];

        // The selector `build_task_prompt` delegates to now holds the match,
        // so its source is part of this function's effective body — checking
        // only the three lines here would guard nothing.
        let selector = include_str!("../task_prompts.rs");
        for needle in [
            "std::fs::",
            "File::open",
            "File::create",
            "Command::new",
            "tokio::fs::",
        ] {
            assert!(
                !body.contains(needle),
                "build_task_prompt body must not contain `{needle}`; body:\n{body}"
            );
            assert!(
                !selector.contains(needle),
                "the task-prompt selector it delegates to must not contain `{needle}` either"
            );
        }
    }

    /// Standing guard for `boot-block` scenario "Every launch path carries
    /// the rule". The rule is appended in exactly one place
    /// ([`compose_launch_prompt`]), so the way a path can lose it is to build
    /// its prompt some other way. This pins the funnel: no launch path may
    /// reach [`submit_prompt_to_pane`] or `build_boot_inject_args` with a
    /// string it composed itself.
    ///
    /// A source check rather than five more tmux end-to-end tests: the claim
    /// is about which code path builds the prompt, and a grep answers that
    /// for every path at once — including ones a future change adds.
    #[test]
    fn every_injecting_path_composes_its_prompt_through_one_helper() {
        for (name, src) in [
            ("main.rs", include_str!("../main.rs")),
            ("commands/launch.rs", include_str!("launch.rs")),
            ("commands/start.rs", include_str!("start.rs")),
            ("commands/supervisor.rs", include_str!("supervisor.rs")),
            ("commands/add.rs", include_str!("add.rs")),
        ] {
            // The pre-change composition helper must be gone everywhere: it
            // joined boot block and prose with no worktree rule. Spelled in
            // two halves so this file's own source does not match the needle
            // it searches for.
            let retired = concat!("combine_boot_and", "_task_prompt");
            assert!(
                !src.contains(retired),
                "{name} still composes a prompt with `{retired}`, which carries \
                 no worktree rule"
            );
            // Any file that injects must also compose.
            let injects =
                src.contains("submit_prompt_to_pane(") || src.contains("build_boot_inject_args(");
            if injects {
                // Either it composes directly, or it takes a prompt from
                // `attach_agent`, which composes via `compose_agent_launch`.
                let composes = [
                    "compose_launch_prompt(",
                    "compose_agent_launch(",
                    "attach_agent(",
                ]
                .iter()
                .any(|needle| src.contains(needle));
                assert!(
                    composes,
                    "{name} injects a prompt but never composes one — every injecting \
                     path must go through compose_launch_prompt so it carries the \
                     worktree rule"
                );
            }
        }
    }

    // --- auto-mode check (`supervisor-launch`, "A worker launched at auto
    // must start in auto mode") ---

    const SESSION: &str = "paw-mode";
    const MANUAL_SCREEN: &str = "> \n  ⏸ manual mode on (shift+tab to cycle)";

    /// A session receipt for `SESSION` with one worktree per branch, saved
    /// in `store`.
    fn saved_session(store: &crate::session::store::SessionStore, branches: &[&str]) {
        let worktrees: Vec<_> = branches
            .iter()
            .map(|b| {
                serde_json::json!({
                    "branch": b,
                    "worktree_path": format!("/tmp/{b}"),
                    "cli": "claude",
                })
            })
            .collect();
        let session = crate::session::wire::decode_value(serde_json::json!({
            "session_name": SESSION,
            "repo_path": "/tmp/mode-repo",
            "project_name": "mode-repo",
            "created_at": "2026-11-30T10:00:00Z",
            "status": "active",
            "worktrees": worktrees,
        }))
        .expect("a minimal session parses");
        store.create(&session, |_| {}).expect("receipt saved");
    }

    fn recorded(store: &crate::session::store::SessionStore) -> Session {
        session::load_session_from(
            &SessionName::from_recorded(SESSION.to_string()),
            store.dir(),
        )
        .expect("receipt reads")
        .expect("receipt exists")
    }

    /// A check that reads each screen once instead of polling to the
    /// launch deadline.
    fn one_read_check() -> AutoModeCheck {
        AutoModeCheck::with_budget(std::time::Duration::ZERO)
    }

    /// Runs the check for one worker in pane 0 showing `screen`, returning
    /// whether it passed, the finished result and the captured output.
    fn check_one(
        fake: &crate::terminal::fake::FakeBackend,
        worker: &crate::worker::WorkerLaunch,
        screen: &str,
    ) -> (bool, AutoModeCheck, crate::commands::CaptureOutput) {
        let surface = fake.add_surface(SESSION, 0, None);
        fake.script_screens(&surface, &[Some(screen)]);
        let mut out = crate::commands::CaptureOutput::default();
        let mut check = one_read_check();
        let passed = check.check(
            fake,
            &SessionName::from_recorded(SESSION.to_string()),
            0,
            "feat/a",
            worker,
            &std::collections::HashMap::<String, config::CustomCli>::new(),
            &mut out,
        );
        (passed, check, out)
    }

    #[test]
    fn a_worker_that_falls_back_to_manual_fails_the_start() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = crate::session::store::SessionStore::in_dir(dir.path());
        saved_session(&store, &["feat/a"]);
        let fake = crate::terminal::fake::FakeBackend::new();
        let worker = crate::worker::WorkerLaunch::plain("claude", config::ApprovalLevel::Auto);

        let (passed, check, mut out) = check_one(&fake, &worker, MANUAL_SCREEN);
        let result = check.finish_start(
            &fake,
            &store,
            dir.path(),
            &SessionName::from_recorded(SESSION.to_string()),
            &mut out,
        );

        assert!(!passed, "a worker in manual mode gets no prompt");
        let err = result.expect_err("start fails");
        assert_eq!(err.exit_code(), crate::error::exit_code::ERROR);
        let error = format!("error: {err}");
        assert!(error.contains("'feat/a' started in manual mode"), "{error}");
        assert!(error.contains("[workers] approval"), "{error}");
        assert!(
            fake.operations()
                .contains(&crate::terminal::fake::Operation::CloseSession(
                    SESSION.to_string()
                )),
            "the session the start created is closed"
        );
        assert_eq!(recorded(&store).status, SessionStatus::Stopped);
    }

    #[test]
    fn a_worker_in_auto_mode_passes_the_check() {
        let fake = crate::terminal::fake::FakeBackend::new();
        let worker = crate::worker::WorkerLaunch::plain("claude", config::ApprovalLevel::Auto);

        let (passed, check, out) =
            check_one(&fake, &worker, "> \n  ⏵⏵ auto mode on (shift+tab to cycle)");

        assert!(passed);
        assert!(check.finish().is_ok());
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    #[test]
    fn an_unreadable_mode_warns_and_continues() {
        let fake = crate::terminal::fake::FakeBackend::new();
        let worker = crate::worker::WorkerLaunch::plain("claude", config::ApprovalLevel::Auto);

        let (passed, check, out) = check_one(&fake, &worker, "> \n  ? for shortcuts");

        assert!(passed);
        assert!(check.finish().is_ok());
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        assert!(
            out.warnings[0]
                .starts_with("warning: could not check that 'feat/a' started in auto mode"),
            "{}",
            out.warnings[0]
        );
    }

    #[test]
    fn only_a_worker_at_auto_whose_family_declares_markers_is_checked() {
        for worker in [
            crate::worker::WorkerLaunch::plain("claude", config::ApprovalLevel::AcceptEdits),
            crate::worker::WorkerLaunch::plain("claude", config::ApprovalLevel::Manual),
            crate::worker::WorkerLaunch::plain("codex", config::ApprovalLevel::Auto),
        ] {
            let fake = crate::terminal::fake::FakeBackend::new();

            let (passed, check, out) = check_one(&fake, &worker, MANUAL_SCREEN);

            assert!(passed, "{worker:?} passes unchecked");
            assert!(check.finish().is_ok(), "{worker:?}");
            assert!(out.warnings.is_empty(), "{worker:?}: {:?}", out.warnings);
            assert!(
                !fake
                    .operations()
                    .iter()
                    .any(|op| matches!(op, crate::terminal::fake::Operation::CaptureTail(_))),
                "{worker:?}: its screen is not read"
            );
        }
    }

    #[test]
    fn workers_without_a_mode_share_one_launch_deadline() {
        let budget = std::time::Duration::from_millis(300);
        let fake = crate::terminal::fake::FakeBackend::new();
        let session = SessionName::from_recorded(SESSION.to_string());
        let worker = crate::worker::WorkerLaunch::plain("claude", config::ApprovalLevel::Auto);
        let clis = std::collections::HashMap::<String, config::CustomCli>::new();
        let mut out = crate::commands::CaptureOutput::default();
        let mut check = AutoModeCheck::with_budget(budget);
        let began = std::time::Instant::now();

        for pane in 0..4 {
            let surface = fake.add_surface(SESSION, pane, None);
            fake.script_screens(&surface, &[Some("? for shortcuts")]);
            assert!(check.check(&fake, &session, pane, "feat/a", &worker, &clis, &mut out));
        }

        let took = began.elapsed();
        assert!(took >= budget, "{took:?}");
        assert!(
            took < budget * 2,
            "four workers waited {took:?}, not one {budget:?}"
        );
        assert_eq!(out.warnings.len(), 4, "{:?}", out.warnings);
    }

    #[test]
    fn the_status_line_names_the_mode_a_claude_worker_got() {
        let markers = CliProfile::for_family(CliFamily::Claude)
            .mode_markers()
            .expect("Claude declares mode markers");
        for (screen, mode) in [
            ("⏵⏵ auto mode on (shift+tab to cycle)", LaunchMode::Auto),
            ("⏸ manual mode on", LaunchMode::Other("manual")),
            (
                "⏵⏵ accept edits on (shift+tab to cycle)",
                LaunchMode::Other("accept-edits"),
            ),
            ("⏸ plan mode on", LaunchMode::Other("plan")),
            ("? for shortcuts", LaunchMode::Unknown),
            ("", LaunchMode::Unknown),
        ] {
            assert_eq!(classify_launch_mode(screen, markers), mode, "{screen:?}");
        }
    }
}

#[cfg(test)]
mod permission_seeding_removed_tests {
    //! `approval-command-safety` — "No permission grants are seeded into
    //! agent CLI settings files": `attach_agent` is the per-worktree
    //! provisioning primitive shared by `git paw start` (`supervisor`)
    //! and `git paw add`, and touches no tmux state — so it is exercised
    //! directly here rather than through a full session launch. The
    //! machinery that used to write a settings file / vendor directory
    //! (the curl-allowlist, dev-allowlist and worktree-allowlist seeders)
    //! has been deleted; these tests pin the resulting behaviour.

    use std::path::Path;
    use std::process::Command as StdCommand;

    use tempfile::TempDir;

    use crate::config::{
        ApprovalLevel, BrokerConfig, CustomCli, WorktreeConfig, WorktreePlacement,
    };
    use crate::skills::GateCommands;

    use super::{AttachContext, attach_agent};

    fn git(dir: &Path, args: &[&str]) {
        let out = StdCommand::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("git spawn");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "test@test.com"]);
        git(dir, &["config", "user.name", "Test"]);
        std::fs::write(dir.join("README.md"), "# test").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "initial"]);
    }

    fn attach_ctx<'a>(
        repo_root: &'a Path,
        gate_commands: &'a GateCommands<'a>,
        broker_config: &'a BrokerConfig,
        worktree_runtime: &'a WorktreeConfig,
        clis: &'a std::collections::HashMap<String, CustomCli>,
    ) -> AttachContext<'a> {
        AttachContext {
            repo_root,
            project: "test",
            broker_config,
            agent_cli: "claude",
            approval: &ApprovalLevel::Manual,
            profile: None,
            profile_args: None,
            role_skill: None,
            mcp_attached: false,
            packages: &[],
            gate_commands,
            session_backends: &[],
            inter_agent_rules_peers: None,
            strict_guard: true,
            no_rebase: true,
            placement: WorktreePlacement::Sibling,
            worktree_runtime,
            clis,
            warnings: Box::leak(Box::default()),
        }
    }

    /// The first message `compose_agent_launch` builds for a `paw-stub`
    /// worker configured by `stub`, with the MCP server attached or not.
    fn paw_stub_launch_prompt(stub: CustomCli, mcp_attached: bool) -> String {
        let repo = Path::new("/tmp/repo");
        let gate_commands = GateCommands::default();
        let broker_config = BrokerConfig::default();
        let worktree_runtime = WorktreeConfig::default();
        let clis = std::collections::HashMap::from([("paw-stub".to_string(), stub)]);
        let ctx = AttachContext {
            agent_cli: "paw-stub",
            mcp_attached,
            ..attach_ctx(
                repo,
                &gate_commands,
                &broker_config,
                &worktree_runtime,
                &clis,
            )
        };
        super::compose_agent_launch(&ctx, "feat/a", None, Path::new("/tmp/wt-feat-a")).0
    }

    const PAW_STUB_HELPER_REGISTER: &str =
        ".git-paw/skills/coordination/scripts/broker.sh --agent feat-a status booting";

    /// `boot-block` "Launch path renders the opted-in form": an `mcp = true`
    /// CLI whose launch attaches the server gets the publish tools.
    #[test]
    fn mcp_opt_in_with_attached_server_renders_tool_form() {
        let prompt = paw_stub_launch_prompt(
            CustomCli {
                command: "paw-stub".to_string(),
                mcp: Some(true),
                ..CustomCli::default()
            },
            true,
        );
        assert!(
            prompt.contains("Call the `publish_status` tool"),
            "an attached, opted-in CLI gets the MCP form:\n{prompt}"
        );
    }

    /// `boot-block` "An opted-in CLI without an attached server reaches the
    /// worker in the helper form": every launch path today attaches nothing.
    #[test]
    fn mcp_opt_in_without_attached_server_reaches_worker_as_helper_form() {
        let prompt = paw_stub_launch_prompt(
            CustomCli {
                command: "paw-stub".to_string(),
                mcp: Some(true),
                ..CustomCli::default()
            },
            false,
        );
        assert!(prompt.contains(PAW_STUB_HELPER_REGISTER), "{prompt}");
        assert!(
            !prompt.contains("publish_status"),
            "no MCP tool is named without the server:\n{prompt}"
        );
    }

    /// `cli-provider` "A declared family reaches the worker's boot prompt end
    /// to end": a `family = "claude"` CLI without the server gets the helper
    /// form.
    #[test]
    fn declared_family_without_attached_server_reaches_worker_as_helper_form() {
        let prompt = paw_stub_launch_prompt(
            CustomCli {
                command: "paw-stub".to_string(),
                family: Some("claude".to_string()),
                ..CustomCli::default()
            },
            false,
        );
        assert!(prompt.contains(PAW_STUB_HELPER_REGISTER), "{prompt}");
        assert!(
            !prompt.contains("publish_status"),
            "no MCP tool is named without the server:\n{prompt}"
        );
    }

    /// No launch path attaches git-paw's MCP server yet.
    #[test]
    fn every_worker_launch_builder_leaves_the_mcp_server_unattached() {
        let config = crate::config::PawConfig::default();
        assert!(!crate::worker::WorkerLaunch::plain("claude", ApprovalLevel::Auto).mcp_attached);
        assert!(
            !crate::worker::WorkerLaunch::resolve(
                &crate::worker::WorkerChoice::cli("claude"),
                &config,
                ApprovalLevel::Auto,
            )
            .expect("a plain CLI resolves")
            .mcp_attached
        );
    }

    /// Scenario "No vendor settings directory is created in a worktree": a
    /// freshly attached worktree gets no `.claude/` directory and no
    /// `.claude/` line in its worktree-local `info/exclude`.
    #[test]
    fn attach_agent_creates_no_claude_directory_or_exclude_entry() {
        let sandbox = TempDir::new().unwrap();
        let repo = sandbox.path().join("repo");
        init_repo(&repo);

        let gate_commands = GateCommands::default();
        let broker_config = BrokerConfig::default();
        let worktree_runtime = WorktreeConfig::default();
        let clis = std::collections::HashMap::new();
        let ctx = attach_ctx(
            &repo,
            &gate_commands,
            &broker_config,
            &worktree_runtime,
            &clis,
        );

        let attached = attach_agent(
            &ctx,
            "feat-a",
            None,
            0,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("attach_agent succeeds");
        let wt_path = attached.entry.worktree_path.clone();

        assert!(
            !wt_path.join(".claude").exists(),
            "attach_agent must not create a .claude/ directory in the worktree"
        );

        let exclude_out = StdCommand::new("git")
            .current_dir(&wt_path)
            .args(["rev-parse", "--git-path", "info/exclude"])
            .output()
            .expect("git rev-parse --git-path info/exclude");
        assert!(exclude_out.status.success());
        let raw = String::from_utf8_lossy(&exclude_out.stdout)
            .trim()
            .to_string();
        let exclude_path = if Path::new(&raw).is_absolute() {
            std::path::PathBuf::from(raw)
        } else {
            wt_path.join(raw)
        };
        let exclude_contents = std::fs::read_to_string(&exclude_path).unwrap_or_default();
        assert!(
            !exclude_contents.lines().any(|l| l.trim() == ".claude/"),
            "attach_agent must not add a .claude/ exclude entry; got: {exclude_contents:?}"
        );
    }

    /// Scenario "Pre-existing settings files are left untouched": a settings
    /// file that predates this change (or was hand-maintained by a user)
    /// survives a session re-attach byte-identical.
    #[test]
    fn attach_agent_leaves_a_pre_existing_settings_file_byte_identical() {
        let sandbox = TempDir::new().unwrap();
        let repo = sandbox.path().join("repo");
        init_repo(&repo);

        let gate_commands = GateCommands::default();
        let broker_config = BrokerConfig::default();
        let worktree_runtime = WorktreeConfig::default();
        let clis = std::collections::HashMap::new();
        let ctx = attach_ctx(
            &repo,
            &gate_commands,
            &broker_config,
            &worktree_runtime,
            &clis,
        );

        // First attach creates the worktree.
        let attached = attach_agent(
            &ctx,
            "feat-b",
            None,
            0,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("first attach succeeds");
        let wt_path = attached.entry.worktree_path.clone();

        // A user (or a pre-removal git-paw) wrote a settings file by hand.
        let settings_dir = wt_path.join(".claude");
        std::fs::create_dir_all(&settings_dir).unwrap();
        let settings = settings_dir.join("settings.json");
        let sentinel = r#"{"allowed_bash_prefixes":["my-custom-tool"]}"#;
        std::fs::write(&settings, sentinel).unwrap();

        // Re-attach the SAME branch — `create_worktree` is idempotent for an
        // existing worktree/branch pair, mirroring the recovery/resume path.
        attach_agent(
            &ctx,
            "feat-b",
            None,
            0,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("second attach succeeds");

        let after = std::fs::read_to_string(&settings).unwrap();
        assert_eq!(
            after, sentinel,
            "a pre-existing settings file must be left byte-identical"
        );
    }

    /// Asserts `id` matches the v4 UUID shape
    /// (`xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx`).
    fn assert_v4_uuid_shape(id: &str) {
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12],
            "not a v4 UUID shape: {id}"
        );
        assert!(parts[2].starts_with('4'), "version nibble must be 4: {id}");
    }

    /// Spec scenario "Claude worker is launched with an assigned id"
    /// (`worker-session-id-capture`).
    #[test]
    fn attach_agent_assigns_a_claude_worker_a_session_id() {
        let sandbox = TempDir::new().unwrap();
        let repo = sandbox.path().join("repo");
        init_repo(&repo);

        let gate_commands = GateCommands::default();
        let broker_config = BrokerConfig::default();
        let worktree_runtime = WorktreeConfig::default();
        let clis = std::collections::HashMap::new();
        let ctx = attach_ctx(
            &repo,
            &gate_commands,
            &broker_config,
            &worktree_runtime,
            &clis,
        );

        let attached = attach_agent(
            &ctx,
            "feat-x",
            None,
            0,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("attach_agent succeeds");

        let id = attached
            .entry
            .cli_session_id
            .as_deref()
            .expect("cli_session_id is assigned for claude");
        assert_v4_uuid_shape(id);
        assert!(
            attached
                .pane
                .launch_command
                .contains(&format!("--session-id {id}")),
            "pane command should carry --session-id <id>, got: {}",
            attached.pane.launch_command
        );
        // `session-state`, "Assignment records not started".
        assert_eq!(attached.entry.conversation_started, Some(false));
    }

    /// Spec scenario "Each worker gets a distinct id".
    #[test]
    fn attach_agent_assigns_distinct_ids_to_each_worker() {
        let sandbox = TempDir::new().unwrap();
        let repo = sandbox.path().join("repo");
        init_repo(&repo);

        let gate_commands = GateCommands::default();
        let broker_config = BrokerConfig::default();
        let worktree_runtime = WorktreeConfig::default();
        let clis = std::collections::HashMap::new();
        let ctx = attach_ctx(
            &repo,
            &gate_commands,
            &broker_config,
            &worktree_runtime,
            &clis,
        );

        let ids: Vec<String> = ["feat-1", "feat-2", "feat-3"]
            .iter()
            .map(|branch| {
                attach_agent(
                    &ctx,
                    branch,
                    None,
                    0,
                    &mut crate::commands::CaptureOutput::default(),
                )
                .expect("attach_agent succeeds")
                .entry
                .cli_session_id
                .expect("cli_session_id is assigned")
            })
            .collect();

        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), 3, "each worker must get a distinct id");
    }

    /// Spec scenario "CLI without an assignment template launches unchanged".
    #[test]
    fn attach_agent_leaves_a_cli_without_a_template_unchanged() {
        let sandbox = TempDir::new().unwrap();
        let repo = sandbox.path().join("repo");
        init_repo(&repo);

        let gate_commands = GateCommands::default();
        let broker_config = BrokerConfig::default();
        let worktree_runtime = WorktreeConfig::default();
        let clis = std::collections::HashMap::new();
        let ctx = AttachContext {
            repo_root: &repo,
            project: "test",
            broker_config: &broker_config,
            agent_cli: "codex",
            approval: &ApprovalLevel::Manual,
            profile: None,
            profile_args: None,
            role_skill: None,
            mcp_attached: false,
            packages: &[],
            gate_commands: &gate_commands,
            session_backends: &[],
            inter_agent_rules_peers: None,
            strict_guard: true,
            no_rebase: true,
            placement: WorktreePlacement::Sibling,
            worktree_runtime: &worktree_runtime,
            clis: &clis,
            warnings: &std::cell::RefCell::default(),
        };

        let attached = attach_agent(
            &ctx,
            "feat-codex",
            None,
            0,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("attach_agent succeeds");

        assert_eq!(attached.pane.launch_command, "codex");
        assert_eq!(attached.entry.cli_session_id, None);
        assert_eq!(attached.entry.conversation_started, None);
    }

    /// `session-state`, "Submitting the first prompt records started": the
    /// marker changes only on the named entries that carry a session id.
    #[test]
    fn the_conversation_marker_is_set_only_on_named_entries_with_an_id() {
        use crate::commands::launch::set_conversation_marker;
        use crate::domain::SessionName;
        use crate::session::{Session, SessionStatus, WorktreeEntry};
        let entry = |branch: &str, id: Option<&str>| WorktreeEntry {
            branch: branch.to_string(),
            worktree_path: crate::domain::WorktreePath::new(std::path::PathBuf::from("/wt")),
            cli: "claude".to_string(),
            profile: None,
            branch_created: false,
            base_branch: None,
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: None,
            cli_session_id: id.map(String::from),
            conversation_started: id.map(|_| false),
            spec_id: None,
            ..crate::session::test_support::worktree_entry()
        };
        let mut session = Session {
            session_name: SessionName::from_recorded("paw-x".to_string()),
            repo_path: std::path::PathBuf::from("/repo"),
            project_name: "x".to_string(),
            created_at: std::time::UNIX_EPOCH,
            status: SessionStatus::Active,
            worktrees: vec![
                entry("feat/a", Some("a")),
                entry("feat/b", Some("b")),
                entry("feat/c", None),
            ],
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
        };
        set_conversation_marker(&mut session, &["feat/a", "feat/c"], Some(true));
        let markers: Vec<_> = session
            .worktrees
            .iter()
            .map(|w| w.conversation_started)
            .collect();
        assert_eq!(markers, vec![Some(true), Some(false), None]);
    }

    /// Spec scenario "Assignment follows approval flags".
    #[test]
    fn attach_agent_appends_session_id_after_approval_flags() {
        let sandbox = TempDir::new().unwrap();
        let repo = sandbox.path().join("repo");
        init_repo(&repo);

        let gate_commands = GateCommands::default();
        let broker_config = BrokerConfig::default();
        let worktree_runtime = WorktreeConfig::default();
        let clis = std::collections::HashMap::new();
        let ctx = AttachContext {
            repo_root: &repo,
            project: "test",
            broker_config: &broker_config,
            agent_cli: "claude",
            approval: &ApprovalLevel::FullAuto,
            profile: None,
            profile_args: None,
            role_skill: None,
            mcp_attached: false,
            packages: &[],
            gate_commands: &gate_commands,
            session_backends: &[],
            inter_agent_rules_peers: None,
            strict_guard: true,
            no_rebase: true,
            placement: WorktreePlacement::Sibling,
            worktree_runtime: &worktree_runtime,
            clis: &clis,
            warnings: &std::cell::RefCell::default(),
        };

        let attached = attach_agent(
            &ctx,
            "feat-full-auto",
            None,
            0,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("attach_agent succeeds");

        let flags_pos = attached
            .pane
            .launch_command
            .find("--dangerously-skip-permissions")
            .expect("approval flag present");
        let session_pos = attached
            .pane
            .launch_command
            .find("--session-id")
            .expect("session-id flag present");
        assert!(
            flags_pos < session_pos,
            "--dangerously-skip-permissions must precede --session-id, got: {}",
            attached.pane.launch_command
        );
    }

    /// Spec scenarios "Start and add build identical commands" and
    /// "Arguments are appended" (`cli-provider`): the pane command
    /// `attach_agent` builds for `add` and supervised start is the bare
    /// start command for the same CLI plus its session id, `args` included.
    #[test]
    fn attach_agent_builds_the_start_command_plus_its_session_id() {
        use crate::agent_cli::{CliProfile, LaunchSession};

        let sandbox = TempDir::new().unwrap();
        let repo = sandbox.path().join("repo");
        init_repo(&repo);

        let gate_commands = GateCommands::default();
        let broker_config = BrokerConfig::default();
        let worktree_runtime = WorktreeConfig::default();
        let clis = std::collections::HashMap::from([(
            "claude".to_string(),
            CustomCli {
                command: "claude".to_string(),
                args: Some("--model sonnet".to_string()),
                ..CustomCli::default()
            },
        )]);
        let mut ctx = attach_ctx(
            &repo,
            &gate_commands,
            &broker_config,
            &worktree_runtime,
            &clis,
        );
        ctx.approval = &ApprovalLevel::Auto;

        let attached = attach_agent(
            &ctx,
            "feat-args",
            None,
            0,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("attach_agent succeeds");
        let id = attached.entry.cli_session_id.expect("claude gets an id");
        let start_command = CliProfile::resolve("claude", &clis)
            .launch_command(&ApprovalLevel::Auto, LaunchSession::None);

        assert_eq!(
            start_command,
            "env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false claude --model sonnet --setting-sources project,local --permission-mode auto"
        );
        // A version-1 `auto` loads as `accept-edits`, which launches the
        // command v0.20.0 built for `auto`, byte for byte.
        assert_eq!(
            CliProfile::resolve("claude", &clis)
                .launch_command(&ApprovalLevel::AcceptEdits, LaunchSession::None),
            "env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false claude --model sonnet --setting-sources project,local --permission-mode acceptEdits"
        );
        assert_eq!(
            attached.pane.launch_command,
            format!("{start_command} --session-id {id}")
        );
    }

    /// Spec scenario "The role skill is injected after the coordination
    /// skill": a worker launched with a profile whose role skill is a
    /// repository skill gets the coordination skill, then the role skill, in
    /// its managed block, and its entry records the profile.
    #[test]
    fn the_role_skill_is_injected_after_the_coordination_skill() {
        let sandbox = TempDir::new().unwrap();
        let repo = sandbox.path().join("repo");
        init_repo(&repo);
        let skill_dir = repo.join(".agents/skills/reviewer");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: reviewer\ndescription: Reviews changes\n---\nREVIEWER-ROLE\n",
        )
        .unwrap();

        let gate_commands = GateCommands::default();
        let broker_config = BrokerConfig {
            enabled: true,
            ..BrokerConfig::default()
        };
        let worktree_runtime = WorktreeConfig::default();
        // `claude` launched through `echo`, so the profile's CLI is available
        // on any machine.
        let clis = std::collections::HashMap::from([(
            "claude".to_string(),
            CustomCli {
                command: "echo".to_string(),
                ..CustomCli::default()
            },
        )]);
        let packages = crate::skills::resolve_worktree_packages(
            crate::skills::WorktreeInputs {
                broker_enabled: true,
                docs_base_url_configured: false,
                ..Default::default()
            },
            &repo,
        )
        .unwrap();
        let mut ctx = attach_ctx(
            &repo,
            &gate_commands,
            &broker_config,
            &worktree_runtime,
            &clis,
        );
        ctx.packages = &packages;
        ctx.profile = Some("review");
        ctx.role_skill = Some("reviewer");

        let attached = attach_agent(
            &ctx,
            "feat-review",
            None,
            0,
            &mut crate::commands::CaptureOutput::default(),
        )
        .expect("attach_agent succeeds");

        let block = std::fs::read_to_string(
            attached
                .entry
                .worktree_path
                .join(crate::agents::SIDECAR_REL_PATH),
        )
        .unwrap();
        let coordination = block
            .find("## Coordination Skills")
            .expect("coordination skill present");
        let role = block.find("REVIEWER-ROLE").expect("role skill present");
        assert!(coordination < role, "{block}");
        assert!(block.contains("## Role skill: reviewer"), "{block}");
        assert_eq!(attached.entry.profile.as_deref(), Some("review"));
    }

    /// Spec scenario "An ambiguous shim is refused" (`cli-provider`). `git`
    /// is always on PATH, so a `[clis.git]` entry pointing elsewhere is
    /// ambiguous.
    #[test]
    fn attach_agent_refuses_an_ambiguous_shim_before_creating_the_worktree() {
        let sandbox = TempDir::new().unwrap();
        let repo = sandbox.path().join("repo");
        init_repo(&repo);
        let other = sandbox.path().join("other-agent");
        std::fs::write(&other, "#!/bin/sh\n").unwrap();

        let gate_commands = GateCommands::default();
        let broker_config = BrokerConfig::default();
        let worktree_runtime = WorktreeConfig::default();
        let clis = std::collections::HashMap::from([(
            "git".to_string(),
            CustomCli {
                command: other.to_string_lossy().into_owned(),
                ..CustomCli::default()
            },
        )]);
        let mut ctx = attach_ctx(
            &repo,
            &gate_commands,
            &broker_config,
            &worktree_runtime,
            &clis,
        );
        ctx.agent_cli = "git";

        let Err(err) = attach_agent(
            &ctx,
            "feat-shim",
            None,
            0,
            &mut crate::commands::CaptureOutput::default(),
        ) else {
            panic!("an ambiguous shim must be refused");
        };
        let msg = err.to_string();
        assert!(msg.contains(&*other.to_string_lossy()), "{msg}");
        assert!(msg.contains("[clis.git] command"), "{msg}");
        let branches = StdCommand::new("git")
            .current_dir(&repo)
            .args(["branch", "--list", "feat-shim"])
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&branches.stdout).trim().is_empty(),
            "no worktree branch may be created for a refused launch"
        );
    }
}
