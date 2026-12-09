//! CLI argument parsing.
//!
//! Defines the command-line interface using `clap` v4 with derive macros.
//! All subcommands, flags, and options are declared here.

use clap::{ArgGroup, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

use crate::specs::SpecBackendKind;

/// Spec format selector for the `--specs-format` flag.
///
/// Four formats are supported:
/// - `openspec` — `openspec/changes/<name>/` directory layout.
/// - `markdown` — single-file Markdown specs with YAML frontmatter.
/// - `speckit` — GitHub Spec Kit `specs/<feature>/` layout.
/// - `superpowers` — obra/superpowers `docs/superpowers/plans/*.md` documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[clap(rename_all = "lowercase")]
pub enum SpecsFormat {
    /// `OpenSpec` format (directory of `<change>/tasks.md`).
    Openspec,
    /// Markdown format (one `.md` file per spec with frontmatter).
    Markdown,
    /// Spec Kit format (`specs/<feature>/`).
    Speckit,
    /// Superpowers format (`docs/superpowers/plans/*.md` writing-plans docs).
    Superpowers,
}

impl SpecsFormat {
    /// Returns the format's wire name (the `[specs] type` value).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        SpecBackendKind::from(self).as_str()
    }
}

impl From<SpecsFormat> for SpecBackendKind {
    fn from(format: SpecsFormat) -> Self {
        match format {
            SpecsFormat::Openspec => Self::OpenSpec,
            SpecsFormat::Markdown => Self::Markdown,
            SpecsFormat::Speckit => Self::SpecKit,
            SpecsFormat::Superpowers => Self::Superpowers,
        }
    }
}

/// Parallel AI Worktrees — orchestrate multiple AI coding CLI sessions
/// across git worktrees from a single terminal using tmux.
#[derive(Debug, Parser)]
#[command(
    name = "git-paw",
    version,
    about = "Parallel AI Worktrees — orchestrate multiple AI coding CLI sessions across git worktrees",
    long_about = "git-paw orchestrates multiple AI coding CLI sessions (Claude, Codex, Antigravity, etc.) \
                  across git worktrees from a single terminal using tmux. Each branch gets its own \
                  worktree and AI session, running in parallel.",
    after_help = "\x1b[1mQuick Start:\x1b[0m\n\n  \
                  # Launch interactive session (picks CLI and branches)\n  \
                  git paw\n\n  \
                  # Use Claude on specific branches\n  \
                  git paw start --cli claude --branches feat/auth,feat/api\n\n  \
                  # Check session status\n  \
                  git paw status\n\n  \
                  # Diagnose the environment before launching\n  \
                  git paw doctor\n\n  \
                  # Pause session (detaches client, stops broker, keeps CLIs alive)\n  \
                  git paw pause\n\n  \
                  # Stop session (kills CLIs, preserves worktrees for later)\n  \
                  git paw stop\n\n  \
                  # Remove everything\n  \
                  git paw purge"
)]
pub struct Cli {
    /// Subcommand to run. Defaults to `start` if omitted.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Available subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Launch a new session or reattach to an existing one
    #[command(
        about = "Launch a new session or reattach to an existing one",
        long_about = "Smart start: reattaches if a session is active, recovers if stopped/crashed, \
                      or launches a new interactive session.\n\n\
                      Before any agent pane, every start installs the bundled skill packages at \
                      the repository root under .git-paw/skills/ (rewriting only files that are \
                      missing or differ from a render of the current config), and each agent \
                      worktree gets its selected packages under its own .git-paw/skills/.\n\n\
                      A session left with no agents (every one removed with `git paw remove`) \
                      never silently drops a launch selection (`--branches`, `--specs`, \
                      `--from-all-specs`): a stopped one is replaced by a fresh session running \
                      the selection, and a running one is refused with a pointer to \
                      `git paw add`, which refills it. A session that still has agents is \
                      revived as before, with a one-line notice that the selection was not \
                      applied.\n\n\
                      With `--unattended`, a repository that already has a coordinated session \
                      gets a new drive loop bound to it instead: the session is driven as it \
                      stands when active, revived first when paused, recovered first when \
                      stopped. Launch-selection flags are not applied to a live session (a \
                      one-line notice says so), so \
                      re-running the command that launched a wave drives it again after its \
                      loop exits. Only one drive loop may drive a session at a time. With \
                      `[drive] budget_max_tokens` / `budget_max_cost` set, the loop stops \
                      starting work on a breach; `budget_on_exhausted = \"abandon\"` ends the \
                      run non-zero.\n\n\
                      By default, every existing agent branch is rebased onto the repository's \
                      default branch (whatever `origin/HEAD` tracks — typically `main`) before \
                      its worktree is opened, so agents always start from current main. Pass \
                      `--no-rebase` to skip this step and reproduce the pre-v0.6 behaviour \
                      (useful when you have local pinned SHAs or are deliberately working off a \
                      stale baseline). If the rebase hits a conflict, the affected branch is \
                      left at its pre-rebase HEAD and `git paw start` exits with an error \
                      listing the conflicting files. The rebase runs inside the branch's own \
                      worktree, never in the main checkout, and never over uncommitted work: \
                      when that worktree has uncommitted changes, the rebase is skipped with a \
                      notice on stderr and the changes are left untouched.\n\n\
                      Examples:\n  \
                      git paw start\n  \
                      git paw start --cli claude\n  \
                      git paw start --cli claude --branches feat/auth,feat/api\n  \
                      git paw start --from-all-specs\n  \
                      git paw start --from-all-specs --cli claude\n  \
                      git paw start --specs add-auth,fix-session\n  \
                      git paw start --specs   # opens spec picker (TTY required)\n  \
                      git paw start --dry-run\n  \
                      git paw start --preset backend\n  \
                      git paw start --profile routine --branches feat/auth   # worker profile from [profiles.routine]\n  \
                      git paw start --coordinated   # agents only; your own session orchestrates\n  \
                      git paw start --bare   # worktrees and agent panes only (overrides config)\n  \
                      git paw start --no-rebase   # skip rebasing agent branches onto the default branch\n  \
                      git paw start --unattended --from-all-specs   # drive the wave; re-run to drive it again"
    )]
    Start {
        /// AI CLI to use (e.g., claude, codex, agy). Skips CLI picker if provided.
        #[arg(long, help = "AI CLI to use (skips CLI picker)")]
        cli: Option<String>,

        /// Worker profile (`[profiles.<name>]`, `kind = "worker"`) for every
        /// branch. Skips the CLI picker.
        #[arg(
            long,
            value_name = "NAME",
            conflicts_with_all = ["cli", "preset"],
            help = "Worker profile from [profiles.<name>] for every branch (skips CLI picker)"
        )]
        profile: Option<String>,

        /// Comma-separated branch names. Skips branch picker if provided.
        #[arg(
            long,
            value_delimiter = ',',
            help = "Comma-separated branches (skips branch picker)"
        )]
        branches: Option<Vec<String>>,

        /// Launch worktrees for every discovered spec across all configured formats.
        #[arg(
            long,
            alias = "from-specs",
            help = "Launch from every discovered spec across all configured formats"
        )]
        from_all_specs: bool,

        /// Narrow the session to named specs, or open the multi-select picker
        /// when given without values.
        ///
        /// `--specs add-auth,fix-session` runs only those specs. Bare `--specs`
        /// opens a multi-select picker; an interactive terminal is required
        /// (otherwise the command exits with an actionable error pointing at
        /// `--specs NAME[,NAME...]` and `--from-all-specs`).
        ///
        /// Mutually exclusive with `--from-all-specs`.
        #[arg(
            long,
            value_delimiter = ',',
            num_args = 0..,
            conflicts_with = "from_all_specs",
            help = "Comma-separated spec names; bare flag opens picker (TTY required)"
        )]
        specs: Option<Vec<String>>,

        /// Override the spec format used for `--from-all-specs` / `--specs` scanning.
        ///
        /// Accepted values: `openspec`, `markdown`, `speckit`, `superpowers`.
        /// Overrides the `[specs] type` setting in `.git-paw/config.toml`. There
        /// is no filesystem auto-detection — the format is resolved only from
        /// this flag or the `[specs]` config.
        #[arg(
            long,
            value_enum,
            help = "Override spec format (openspec, markdown, speckit, superpowers)"
        )]
        specs_format: Option<SpecsFormat>,

        /// Preview the session plan without executing.
        #[arg(
            long,
            help = "Preview the session plan without executing; each worker's `runs:` line is its exact pane command"
        )]
        dry_run: bool,

        /// Use a named preset from config.
        #[arg(long, help = "Use a named preset from config")]
        preset: Option<String>,

        /// Start this session in coordinated mode.
        ///
        /// Builds one coding agent per pane, behind the dashboard at pane 0
        /// when `--dashboard` or `[dashboard] enabled` turns it on. No pane
        /// runs an orchestrator:
        /// the orchestrator is your own agent session outside tmux, pointed
        /// at the context the launch writes to `.git-paw/AGENTS.local.md`
        /// and prints with the attach hint. The agents' CLI resolves from
        /// `--cli`, then `default_cli`, then `[orchestrator] cli`.
        #[arg(
            long,
            alias = "supervisor",
            default_value_t = false,
            help = "Start in coordinated mode: one coding agent per pane; orchestrate from your own session via .git-paw/AGENTS.local.md"
        )]
        coordinated: bool,

        /// Start this session in bare mode, overriding `default_mode`.
        #[arg(
            long,
            alias = "no-supervisor",
            conflicts_with = "coordinated",
            default_value_t = false,
            help = "Start in bare mode (worktrees and agent panes only), overriding default_mode in config"
        )]
        bare: bool,

        /// Open the usage-and-events dashboard at pane 0 for this launch,
        /// whatever `[dashboard] enabled` says.
        ///
        /// The dashboard shows token and cost usage per agent against the
        /// budget caps, and the broker's event log. It needs the broker: a
        /// launch without the broker refuses the flag before creating any
        /// worktree.
        #[arg(
            long,
            default_value_t = false,
            help = "Open the usage-and-events dashboard at pane 0 for this launch (needs the broker)"
        )]
        dashboard: bool,

        /// Launch even when selected specs have uncommitted changes.
        #[arg(
            long,
            help = "Launch even when selected specs have uncommitted changes"
        )]
        force: bool,

        /// Skip rebasing existing agent branches onto the default branch
        /// before opening their worktrees.
        ///
        /// By default, `git paw start` rebases every existing agent branch
        /// onto the repository's default branch (whatever `origin/HEAD`
        /// tracks, typically `main`) before opening or reopening its
        /// worktree, so agents always start from current `main`. Pass
        /// `--no-rebase` to skip the rebase step entirely and reproduce the
        /// pre-v0.6 behaviour. Newly created branches (no prior commits) are
        /// not rebased regardless of this flag. Without it, the rebase runs in
        /// the branch's own worktree, never in the main checkout, and a
        /// worktree with uncommitted changes is not rebased; a notice on
        /// stderr says so.
        #[arg(
            long,
            default_value_t = false,
            help = "Skip rebasing existing agent branches onto the default branch before opening worktrees"
        )]
        no_rebase: bool,

        /// Cap on coding agents for this launch, overriding `[layout]
        /// max_agents` (default 25).
        ///
        /// Recorded with the session, so `git paw add` keeps refusing past
        /// this cap whatever the config says later. Must be at least 1.
        #[arg(
            long,
            value_name = "N",
            value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..),
            help = "Most coding agents this session may hold; overrides [layout] max_agents (default 25)"
        )]
        max_agents: Option<usize>,

        /// Run the coordinated wave to completion with no human babysitting.
        ///
        /// Engages coordinated mode (equivalent to `--coordinated`) and then
        /// drives an in-process loop that sweeps every coding-agent pane on a
        /// ~15s cadence: it escalates EVERY live permission prompt for a human
        /// decision WITHOUT blocking the rest of the wave, recovers buffered
        /// input, detects completion and agent CLI unavailability, and exits
        /// with a summary. Designed for detached
        /// operation — it does not require an attached interactive terminal.
        ///
        /// It approves nothing. git-paw makes no safety decision about an
        /// agent's command, so a prompt the agent CLI raises waits for a
        /// human. For a run that is genuinely prompt-free, give the agent CLI
        /// its own allow rules for the commands your workflow needs, or run it
        /// in `full-auto` inside the documented sandbox — see the security
        /// posture chapter.
        ///
        /// The loop is the pump; the orchestrator — your own agent session
        /// outside tmux — is the brain. Every judgment call (a permission
        /// prompt, a worker's question, a merge decision) is a broker review
        /// item the orchestrator reads; nothing is typed into any pane for it,
        /// and the loop never waits on a reply. Nudges directed at a *worker*
        /// are skipped once that worker has finished (broker status `done` or
        /// `verified`) — but NOT while it is merely quiet at
        /// `blocked`/`committed`, which is when the correction loop must still
        /// reach it.
        ///
        /// Set `[drive.correction] auto_loopback = true` to also close the
        /// verify↔fix cycle without a human hop: a failed verification gate
        /// re-engages that worker's pane with the gate's feedback, bounded by
        /// `max_cycles` and ending in the `on_exhausted` policy. It defaults to
        /// off, so an existing unattended setup keeps today's behaviour.
        ///
        /// Run against a repository that already has a coordinated session, it
        /// binds a NEW drive loop to that session rather than refusing or
        /// forking a parallel one — the remedy after a loop ends or is
        /// interrupted. The loop does not end on an idle wave: after about 25
        /// minutes without progress it publishes a heartbeat notice to the
        /// orchestrator on the broker and keeps running. An active session is driven as it
        /// stands (no pane rebuilt, no worktree touched, nothing injected); a
        /// paused one is revived first; a stopped one is recovered first. The
        /// terminal is never attached. Selection flags are NOT applied to a
        /// live session (a one-line notice says so), so re-running the original launch command re-binds.
        /// The loop drives the session's own roster and reaches the broker at
        /// the endpoint recorded for that session, not the configured one. A
        /// session launched in bare mode is refused: it leaves its
        /// prompts for a human to submit.
        ///
        /// At most one drive loop drives a session at a time. A second
        /// `--unattended` while a live loop holds the session's binding
        /// refuses before changing any session, pane or worktree state, naming
        /// the holding process. A binding left by a killed loop lapses, so
        /// there is nothing to clear by hand; `git paw stop` revokes it.
        ///
        /// With `[drive] budget_max_tokens` / `budget_max_cost` set, the
        /// loop stops starting work on a breach; `budget_on_exhausted =
        /// "abandon"` ends the run non-zero.
        ///
        /// Mutually exclusive with `--bare` (they express opposing
        /// intents). May be combined with `--coordinated`, `--from-all-specs`,
        /// `--specs`, `--cli`, and `--branches`.
        #[arg(
            long,
            default_value_t = false,
            conflicts_with = "bare",
            help = "Drive the coordinated wave to completion unattended: escalate every permission prompt for a human decision without blocking the wave, detect completion, exit with a summary (approves nothing). On a repo with a live coordinated session, binds a new drive loop to it instead of launching. With `[drive] budget_max_tokens` / `budget_max_cost` set, the loop stops starting work on a breach; `budget_on_exhausted = \"abandon\"` ends the run non-zero."
        )]
        unattended: bool,
    },

    /// Attach a new worktree + agent pane to a running session
    #[command(
        about = "Attach a new worktree + agent pane to a running session",
        long_about = "Hot-attaches a worktree and agent pane to an already-running session — \
                      no stop/purge/restart, the other agents keep working undisturbed. The \
                      agent grid re-tiles to the layout a start of that many agents would \
                      produce, the new branch is registered in the session, and the agent boots \
                      with the same broker boot block + initial prompt a start-time agent gets. \
                      A running session whose last agent was removed is still running, so `add` \
                      refills it.\n\n\
                      Provide a branch name, or use --from-spec to derive the branch (and CLI) \
                      from a discovered spec. Adding past the session's agent cap (recorded at \
                      launch from --max-agents or [layout] max_agents) is rejected. When the \
                      session is paused, the new pane starts paused too and begins on the next \
                      `git paw start`. The orchestrator (if any) discovers the new agent on its \
                      next broker poll — no restart.\n\n\
                      Works on every session built with the agent grid. A live session started \
                      by an earlier git-paw with the tiled layout is refused: stop it and run \
                      `git paw start` to relaunch it in the grid layout.\n\n\
                      An existing branch is rebased onto the default branch first, as `start` \
                      does, inside the branch's own worktree and never in the main checkout; \
                      --no-rebase skips that. When the branch's worktree has uncommitted \
                      changes, the rebase is skipped automatically (with a notice on stderr) and \
                      the changes are left untouched.\n\n\
                      Examples:\n  \
                      git paw add feat/new-thing\n  \
                      git paw add feat/api --cli codex\n  \
                      git paw add --from-spec add-export\n  \
                      git paw add feat/api --cli codex --no-rebase\n  \
                      git paw add feat/api --profile routine   # worker profile from [profiles.routine]\n  \
                      git paw add feat/api --json              # report the added agent as JSON\n  \
                      git paw add feat/api --cli codex --dry-run  # preview the pane, change nothing"
    )]
    Add {
        /// Branch to attach. Omit when using --from-spec (the branch is
        /// derived from the spec).
        #[arg(
            required_unless_present = "from_spec",
            help = "Branch to attach (omit when using --from-spec)"
        )]
        branch: Option<String>,

        /// AI CLI to launch in the new pane (defaults to the session's CLI).
        #[arg(
            long,
            help = "AI CLI for the new pane (defaults to the session's default CLI)"
        )]
        cli: Option<String>,

        /// Worker profile (`[profiles.<name>]`, `kind = "worker"`) for the new
        /// pane.
        #[arg(
            long,
            value_name = "NAME",
            conflicts_with = "cli",
            help = "Worker profile from [profiles.<name>] for the new pane"
        )]
        profile: Option<String>,

        /// Resolve the branch name and CLI from a discovered spec instead of a
        /// positional branch argument.
        #[arg(
            long,
            conflicts_with = "branch",
            help = "Derive branch + CLI from a spec (OpenSpec change, Markdown spec, Spec Kit feature, or Superpowers plan)"
        )]
        from_spec: Option<String>,

        /// Skip rebasing an existing branch onto the default branch before its
        /// worktree is opened or reused (same meaning as `start --no-rebase`).
        #[arg(
            long,
            default_value_t = false,
            help = "Skip rebasing the existing branch onto the default branch before opening its worktree"
        )]
        no_rebase: bool,

        /// Emit machine-readable JSON instead of the confirmation line.
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,

        /// Preview the added pane's plan without changing anything.
        #[arg(
            long,
            help = "Preview the added pane's plan without changing anything; the `runs:` line is its pane command"
        )]
        dry_run: bool,
    },

    /// Detach a single agent from a running session
    #[command(
        about = "Detach a single agent from a running session",
        long_about = "Removes one agent from an active session: closes its tmux pane, re-tiles \
                      the grid for the smaller agent count, removes its worktree (reusing \
                      `git paw purge`'s per-worktree teardown), and drops it from the session. \
                      The other agents are left untouched.\n\n\
                      Safe by default: `remove` refuses to delete a worktree with uncommitted \
                      changes (it lists what would be lost) unless you pass --force. Pass \
                      --keep-worktree to detach the pane + session entry but leave the worktree \
                      and branch on disk (this skips the uncommitted-work check, since nothing \
                      is deleted). The branch itself is deleted only when git-paw created it \
                      and it is fully merged into the default branch; otherwise it is kept and \
                      reported with its tip SHA and how to resume or discard it. \
                      `remove orchestrator` is refused — use `git paw stop` to end \
                      the whole session. So is removing the agent whose pane is the last \
                      one in a running session's grid (no dashboard pane), since closing \
                      it would close the grid or end the session: end it with `git paw stop` \
                      (keeps worktrees) or `git paw purge`. The orchestrator notices the departure on its next broker \
                      poll (the agent stops heartbeating) — no restart.\n\n\
                      Works on every session built with the agent grid. A live session started \
                      by an earlier git-paw with the tiled layout is refused: stop it and run \
                      `git paw start` to relaunch it in the grid layout.\n\n\
                      Examples:\n  \
                      git paw remove feat/done-thing\n  \
                      git paw remove feat/wip --force\n  \
                      git paw remove feat/keep --keep-worktree\n  \
                      git paw remove feat/done-thing --json    # report the removal as JSON"
    )]
    Remove {
        /// Branch of the agent to remove.
        #[arg(help = "Branch of the agent to remove")]
        branch: String,

        /// Detach the pane + session entry but leave the worktree and branch
        /// on disk (skips the uncommitted-work safety check).
        #[arg(
            long,
            help = "Leave the worktree + branch on disk; only detach the pane and session entry"
        )]
        keep_worktree: bool,

        /// Remove the worktree even when it has uncommitted changes.
        #[arg(
            long,
            help = "Remove even with uncommitted changes (bypass the safety check)"
        )]
        force: bool,

        /// Emit machine-readable JSON instead of the confirmation line.
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,
    },

    /// Integrate branches into a target branch in order, then tear their agents down
    #[command(
        about = "Integrate branches into a target branch in order, then tear their agents down",
        long_about = "Closes the manual loop `init → start → work → finish`: checks that the \
                      branch's worktree is committed, integrates the branch into the target \
                      branch, then tears the agent down the way `git paw remove` does (closes \
                      its pane, runs on_remove, removes its worktree, drops it from the \
                      session).\n\n\
                      The target is --into when given, otherwise the repository's default \
                      branch. A target that does not exist is created at the branch tip. \
                      Integration is fast-forward only unless `[finish] strategy = \
                      \"merge-commit\"` or --merge-commit asks for a merge commit; --ff-only \
                      overrides the config back. A branch the policy cannot integrate is \
                      refused with exit code 3 and nothing changes: rebase it and retry.\n\n\
                      Several branches form a queue, integrated strictly in the order given, \
                      each against the target as the branches before it left it. --verified \
                      queues every agent of the live session whose broker status is verified, \
                      in session order. With --rebase, a branch the target cannot fast-forward \
                      to is rebased onto it only when no path changed on both sides since \
                      their merge base, the merge is clean, its worktree has no uncommitted \
                      tracked changes, it is not published, its agent is idle, and \
                      [orchestrator.gates] test_command is set; the test command then runs in \
                      its worktree and the target is fast-forwarded to exactly the tested tip. \
                      Any failure after the rebase, Ctrl-C included, puts the branch back at \
                      its pre-rebase tip, which is printed first. In a queue a worktree with uncommitted changes is \
                      skipped untouched. Every other branch is skipped, and \
                      after the pass each skipped live agent gets one rebase directive. The \
                      queue prints one line per branch and exits 0 when every branch was \
                      integrated, 3 when any was skipped, and 1 on an error, which stops the \
                      queue and keeps the integrations already made.\n\n\
                      Safe by construction: runs only from the main working tree, refuses \
                      uncommitted or detached work (there is no --force), never switches a \
                      checkout, never force-updates a ref and never pushes. When the target is \
                      checked out it is merged in that checkout, which must be clean. The \
                      branch is deleted only when git-paw created it and the target now \
                      contains it. A worktree git-paw does not manage is left in place.\n\n\
                      Examples:\n  \
                      git paw finish feat/export\n  \
                      git paw finish feat/export --into pr/export\n  \
                      git paw finish feat/export --merge-commit\n  \
                      git paw finish feat/export --json    # report the result as JSON\n  \
                      git paw finish feat/a feat/b feat/c  # a queue, in this order\n  \
                      git paw finish --rebase feat/a feat/b  # rebase disjoint branches\n  \
                      git paw finish --verified --rebase   # every verified agent"
    )]
    Finish {
        /// Branches to integrate, in order.
        #[arg(
            value_name = "BRANCH",
            required_unless_present = "verified",
            help = "Branches to integrate, in this order"
        )]
        branches: Vec<String>,

        /// Queue every verified agent of the live session.
        #[arg(
            long,
            conflicts_with = "branches",
            help = "Queue every agent of the live session whose broker status is verified, in session order"
        )]
        verified: bool,

        /// Rebase provably disjoint branches the target cannot fast-forward to.
        #[arg(
            long,
            help = "Rebase a non-fast-forwardable branch onto the target when it is provably disjoint, re-test it, then integrate it"
        )]
        rebase: bool,

        /// Target branch; the default branch when absent.
        #[arg(
            long,
            value_name = "TARGET",
            help = "Branch to integrate into (default: the repository's default branch); created at the branch tip when missing"
        )]
        into: Option<String>,

        /// Create a merge commit when the target cannot be fast-forwarded.
        #[arg(
            long,
            conflicts_with = "ff_only",
            help = "Create a merge commit when the target cannot be fast-forwarded (overrides [finish] strategy)"
        )]
        merge_commit: bool,

        /// Integrate by fast-forward only.
        #[arg(
            long,
            help = "Integrate by fast-forward only (overrides [finish] strategy)"
        )]
        ff_only: bool,

        /// Emit machine-readable JSON instead of the human lines.
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,
    },

    /// Pause the session (detaches client, stops broker, leaves CLIs running)
    #[command(
        about = "Pause the session (detaches client, stops broker, leaves CLIs running)",
        long_about = "Detaches the tmux client and stops the broker, but leaves all CLI \
                      processes running in the background. This preserves agent conversation \
                      state for instant resume via `git paw start`. RAM stays allocated \
                      (~300 MB per Claude pane).\n\n\
                      Use pause for short breaks (lunch, meetings, end-of-day). For longer \
                      breaks, use `git paw stop` to kill the CLIs and release RAM (worktrees \
                      preserved).\n\n\
                      Example:\n  git paw pause"
    )]
    Pause,

    /// Stop the session (kills tmux, keeps worktrees and state)
    #[command(
        about = "Stop the session (kills tmux, keeps worktrees and state)",
        long_about = "Kills the tmux session and every CLI pane process, but preserves \
                      worktrees and session state on disk. CLI conversation context is lost. \
                      Run `git paw start` later to recover the session with fresh CLI \
                      processes.\n\n\
                      Three teardown verbs:\n  \
                      pause — soft stop (detach + broker stop; CLIs keep running, RAM held)\n  \
                      stop  — kills CLI processes; preserves worktrees on disk (this command)\n  \
                      purge — full reset; removes worktrees and session state, and deletes \
                      only the branches git-paw created that are fully merged (branches \
                      with unmerged commits are kept)\n\n\
                      Examples:\n  git paw stop"
    )]
    Stop,

    /// Remove all worktrees and session state; keeps branches with unmerged commits
    #[command(
        about = "Remove all worktrees and session state; keeps branches with unmerged commits",
        long_about = "Nuclear option: kills the tmux session, removes all worktrees (including \
                      any uncommitted changes in them), and deletes session state. Requires \
                      confirmation unless --force is used.\n\n\
                      Branches: purge deletes only the branches git-paw created that are fully \
                      merged into the default branch — or into the branch they were created \
                      from, which is what makes a wave launched from an integration branch \
                      clean up correctly — printing each with the SHA it was at. A branch \
                      carrying commits in neither, or whose merge state cannot be determined, \
                      is kept, and is reported with its tip SHA and how to resume it \
                      (`git worktree add '<path>' <branch>`) or discard it \
                      (`git branch -d <branch>`, or `-D` when the safe delete would be \
                      refused). Branches that existed before the session are never deleted.\n\n\
                      Uncommitted changes: before it asks (and before --force acts), purge \
                      lists every worktree with uncommitted changes, with its branch, path and \
                      count of changed files; those changes are lost. The prompt defaults to \
                      no.\n\n\
                      Use --stale to purge only sessions whose tmux session is gone (a stale \
                      receipt). Live sessions are left untouched, so --stale is safe in cleanup \
                      scripts. --stale never asks, so it skips and lists a stale session with \
                      uncommitted changes (`git paw start` recovers it); --stale --force also \
                      purges stale sessions with uncommitted work, losing it. --stale \
                      defaults to the current repository; pass \
                      --all-repos to sweep stale receipts across every repository on the \
                      machine (still never touches a live session). A session stopped with \
                      `git paw stop` is never stale; once `git paw remove` has emptied it, \
                      `git paw forget` drops its record without touching worktrees or \
                      branches.\n\n\
                      Examples:\n  git paw purge\n  git paw purge --force\n  \
                      git paw purge --stale\n  git paw purge --stale --force\n  \
                      git paw purge --stale --all-repos"
    )]
    Purge {
        /// Skip the confirmation prompt; never deletes a branch with unmerged commits.
        #[arg(
            long,
            help = "Skip the confirmation prompt; never deletes a branch with unmerged commits"
        )]
        force: bool,
        /// Purge only stale sessions (receipt claims active but tmux is gone).
        #[arg(
            long,
            help = "Purge only stale sessions (receipt claims active but tmux is gone); \
                    live sessions untouched"
        )]
        stale: bool,
        /// Broaden --stale from the current repository to every repository on the machine.
        #[arg(
            long = "all-repos",
            requires = "stale",
            help = "With --stale, sweep every repository's stale receipts instead of just \
                    the current one"
        )]
        all_repos: bool,
    },

    /// Drop a stopped session's record once it lists no agents; deletes no worktree or branch
    #[command(
        about = "Drop a stopped session's record once it lists no agents; deletes no worktree or branch",
        long_about = "Drops the current repository's session record when its tmux session is \
                      gone and it lists no agents: the session file, the discovery file, the \
                      broker log, the AGENTS.md boot block and the post-rewrite hook. No \
                      worktree or branch is deleted, and no process is signalled. It never \
                      prompts.\n\n\
                      To end a finished session without `git paw purge`, run `git paw stop`, \
                      then `git paw remove <branch>` for each agent (it refuses a worktree with \
                      uncommitted changes), then `git paw forget`.\n\n\
                      Refusals (nothing changed, non-zero exit): a session whose tmux session \
                      is running, or whose state cannot be confirmed, names `git paw stop`; a \
                      session that still records agents lists `git paw remove <branch>` for \
                      each. With no session in this repository it says so and exits 0.\n\n\
                      Examples:\n  \
                      git paw stop\n  \
                      git paw remove feat/auth\n  \
                      git paw forget"
    )]
    Forget,

    /// Show session state for the current repo
    #[command(
        about = "Show session state for the current repo",
        long_about = "Displays the current session status, branches, CLIs, and worktree paths \
                      for the repository in the current directory.\n\n\
                      Status is one of 🟢 active (tmux running), 🔵 paused, 🟡 stopped \
                      (tmux not running, or tmux up but every agent pane exited — \
                      `git paw start` recovers those), or 🔴 stale (the receipt claims \
                      active but the tmux session no longer exists — a crash or \
                      release-boundary carry-over). Run `git paw start` to recover a stale \
                      session on its existing worktrees, or `git paw purge --stale` to clear \
                      it (a stale session with uncommitted work is skipped unless --force).\n\n\
                      When this session's own broker reports the wave stalled — nothing has \
                      progressed for longer than `[broker] wave_stall_minutes` (default 30) \
                      — an extra line under `Broker:` names how long: \
                      `wave stalled — no progress for 3h12m`. Progress is a wave phase \
                      advancing or a branch tip moving, and nothing else, so a roster of \
                      agents all reporting `working` can still be stalled. Nothing extra is \
                      printed when the wave is progressing.\n\n\
                      Pass --json for machine-readable output (the `status` field is one of \
                      active/paused/stopped/stale; a `wave` object carrying \
                      last_progress_unix_secs, idle_seconds, stall_threshold_seconds and \
                      stalled is included whenever this session's broker is reachable). Each \
                      worktree carries `usage` (its attributed token usage, or null when \
                      unknown), and `usage_total` sums the known usage of the workers \
                      currently in the session, with `tokens` (every token kind, the same \
                      formula as budget_max_tokens; the drive loop's cap also keeps removed \
                      and headless spend) and an `unknown_workers` count. Each call reads \
                      every worker's transcripts in full.\n\n\
                      Examples:\n  git paw status\n  git paw status --json"
    )]
    Status {
        /// Emit machine-readable JSON instead of the human-readable display.
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,
    },

    /// Reattach the current terminal to the running session for this repo
    #[command(
        about = "Reattach the current terminal to the running session for this repo",
        long_about = "Reattaches the current terminal to the tmux session running for the \
                      repository in the current directory, resolving the session the same \
                      way `git paw status` does (by repository path). Equivalent to \
                      `tmux attach -t paw-<project>`, without needing to know or type the \
                      exact session name.\n\n\
                      Exits with an actionable error when no session is running for this \
                      repo — run `git paw start` to launch one.\n\n\
                      Example:\n  git paw attach"
    )]
    Attach,

    /// List detected and custom AI CLIs
    #[command(
        about = "List detected and custom AI CLIs",
        long_about = "Shows all AI CLIs found on PATH (auto-detected) and any custom CLIs \
                      registered in your config.\n\n\
                      With --json, prints one versioned JSON document listing each CLI's \
                      name, display name, source (detected or custom) and path.\n\n\
                      Examples:\n  \
                      git paw list-clis\n  \
                      git paw list-clis --json"
    )]
    ListClis {
        /// Emit machine-readable JSON instead of the human-readable list.
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,
    },

    /// Register a custom AI CLI
    #[command(
        about = "Register a custom AI CLI",
        long_about = "Adds a custom CLI to your global config (git-paw/config.toml in the platform \
                      config directory: ~/.config on Linux, ~/Library/Application Support on macOS). \
                      The command can be an absolute path or a binary name on PATH.\n\n\
                      Examples:\n  \
                      git paw add-cli my-agent /usr/local/bin/my-agent\n  \
                      git paw add-cli my-agent my-agent --display-name \"My Agent\""
    )]
    AddCli {
        /// Name to register the CLI as.
        #[arg(help = "Name to register the CLI as")]
        name: String,

        /// Command or path to the CLI binary.
        #[arg(help = "Command or path to the CLI binary")]
        command: String,

        /// Optional display name for the CLI.
        #[arg(long, help = "Display name shown in prompts")]
        display_name: Option<String>,
    },

    /// Unregister a custom AI CLI
    #[command(
        about = "Unregister a custom AI CLI",
        long_about = "Removes a custom CLI from your global config. Only custom CLIs can be \
                      removed — auto-detected CLIs cannot.\n\n\
                      Example:\n  git paw remove-cli my-agent"
    )]
    RemoveCli {
        /// Name of the custom CLI to remove.
        #[arg(help = "Name of the custom CLI to remove")]
        name: String,
    },

    /// Apply git-paw's setup items to one AI CLI's own settings
    #[command(
        about = "Apply git-paw's setup items to one AI CLI's own settings",
        long_about = "Writes git-paw's setup items into an AI CLI's own settings, so the CLI \
                      stops prompting for git-paw's helper-script calls. Running this command \
                      is the consent: nothing else in git-paw ever writes those settings.\n\n\
                      The plan is always printed first - every file, every entry, and the \
                      record git-paw keeps so it can undo exactly what it added. Nothing is \
                      written without --yes or a confirmation on a terminal. Run it from the \
                      repository's main checkout, not from a worktree.\n\n\
                      Which items a CLI supports, and whether they have been verified against \
                      that CLI, is reported by `git paw doctor`.\n\n\
                      Exit codes: 0 applied or nothing to do, 1 refused, 2 nothing attempted \
                      (no item flag, item not supported, declined, or no terminal and no \
                      --yes).\n\n\
                      Examples:\n  \
                      git paw setup-cli claude --allowlist --dry-run\n  \
                      git paw setup-cli claude --allowlist --yes\n  \
                      git paw setup-cli claude --undo --yes",
        group = ArgGroup::new("setup_action")
            .args(["allowlist", "trust", "hooks", "undo"])
            .multiple(true)
            .required(true)
    )]
    SetupCli {
        /// CLI identity to set up.
        #[arg(help = "CLI identity to set up (a detected CLI or a [clis.<name>] key)")]
        cli: String,

        /// Pre-approve git-paw's helper-script calls.
        #[arg(
            long,
            help = "Pre-approve git-paw's own helper-script calls, with the rules that stop an \
                    agent rewriting what they run"
        )]
        allowlist: bool,

        /// Pre-accept the repository as a trusted folder.
        #[arg(
            long,
            help = "Pre-accept the repository as a trusted folder (not supported by any CLI yet)"
        )]
        trust: bool,

        /// Install git-paw's lifecycle hooks.
        #[arg(
            long,
            help = "Install git-paw's lifecycle hooks (not supported by any CLI yet)"
        )]
        hooks: bool,

        /// Print the plan and exit without writing anything.
        #[arg(
            long,
            help = "Print the plan and exit without writing anything, even with --yes"
        )]
        dry_run: bool,

        /// Apply the plan without asking for confirmation.
        #[arg(long, help = "Apply the printed plan without asking for confirmation")]
        yes: bool,

        /// Remove the entries git-paw recorded for this CLI.
        #[arg(
            long,
            help = "Remove the entries git-paw recorded for this CLI, limited to the named \
                    items when item flags are given"
        )]
        undo: bool,
    },

    /// Initialize .git-paw/ directory and configuration
    #[command(
        about = "Initialize .git-paw/ directory and configuration",
        long_about = "Creates the .git-paw/ directory with a default config and sets up \
                      .gitignore for logs.\n\n\
                      Also installs every bundled skill package under .git-paw/skills/<package>/ \
                      (its rendered SKILL.md and its helpers under scripts/, with deprecated \
                      compatibility copies under .git-paw/scripts/), among them the orchestrator \
                      skill (rendered with your gate commands) at \
                      .git-paw/skills/orchestrator/SKILL.md and the cli-setup skill beside it \
                      (.git-paw/skills/ is gitignored), and adds an orchestrator pointer section \
                      to the root AGENTS.md. A re-run reports a file as updated only when its \
                      content changed.\n\n\
                      Also the upgrade path after a version bump: re-running init on an \
                      existing config records a missing default_mode and backfills any \
                      missing top-level default key, without modifying settings you have \
                      already set.\n\n\
                      Examples:\n  git paw init"
    )]
    Init,

    /// Internal: render the dashboard in pane 0 as a client of the broker
    #[command(
        hide = true,
        name = "__dashboard",
        about = "Internal: render the dashboard as a client of the broker",
        long_about = "Internal subcommand used by git-paw to render the dashboard TUI in pane 0 \
                      of a session. It holds no broker state: it reads the broker URL from the \
                      saved session and polls the broker over HTTP, showing a 'broker \
                      unreachable' state while the broker is down. Not intended for direct \
                      invocation."
    )]
    Dashboard,

    /// Internal: host the session's broker in its detached service surface
    #[command(
        hide = true,
        name = "__broker",
        about = "Internal: host the session's broker",
        long_about = "Internal subcommand used by git-paw to host a session's broker in a \
                      detached service surface (on tmux, a window named `broker`). It serves \
                      the broker until SIGHUP, until it is orphaned, or until its terminal hangs \
                      up, then flushes the broker log. Not intended for direct invocation."
    )]
    Broker {
        /// Name of the session whose broker this process hosts.
        #[arg(long, value_name = "NAME", help = "Session whose broker to host")]
        session: String,

        /// Path of the session's broker log.
        #[arg(long, value_name = "PATH", help = "Path of the session's broker log")]
        log_path: std::path::PathBuf,

        /// Port the launcher chose, for a fresh launch whose receipt is not
        /// saved yet; a saved receipt's address wins.
        #[arg(long, value_name = "PORT", help = "Port the launcher chose")]
        port: Option<u16>,
    },

    /// Internal: print the effective broker URL for the current repository
    #[command(
        hide = true,
        name = "__broker-url",
        about = "Internal: print the effective broker URL",
        long_about = "Internal subcommand used by the bundled helpers to discover the broker \
                      URL when neither GIT_PAW_BROKER_URL nor a pinned [broker] port is set. \
                      Prints one line: the live session's recorded broker URL, else the pinned \
                      port, else the per-repository default port, for the repository holding \
                      the CURRENT WORKING DIRECTORY. Not intended for direct invocation."
    )]
    BrokerUrl,

    /// Internal: print the root session's broker authority credential
    #[command(
        hide = true,
        name = "__authority",
        about = "Internal: print the session's broker authority credential",
        long_about = "Internal subcommand used by the bundled sweep.sh helper to read the \
                      broker authority credential that verdict messages (agent.verified, and \
                      agent.feedback from the orchestrator) must carry. Prints the credential of \
                      this repository's session; refuses from a linked worktree. Not intended \
                      for direct invocation."
    )]
    Authority,

    /// Internal: record a surface's output stream as an asciinema recording
    #[command(
        hide = true,
        name = "__record",
        about = "Internal: record a surface's output stream as an asciinema recording",
        long_about = "Internal subcommand the terminal backend pipes each coding agent's surface \
                      into. Reads the output stream on stdin until it ends and writes it to PATH \
                      as an asciinema v2 recording, created owner-only (0600). An existing \
                      recording is appended to; a symbolic link, or a file that is not a \
                      recording, is left unchanged and the command fails. Not intended for \
                      direct invocation."
    )]
    Record {
        /// The recording to write.
        #[arg(value_name = "PATH", help = "The recording to write")]
        path: std::path::PathBuf,

        /// The surface's width in columns.
        #[arg(long, value_name = "C", help = "The surface's width in columns")]
        cols: u16,

        /// The surface's height in rows.
        #[arg(long, value_name = "R", help = "The surface's height in rows")]
        rows: u16,
    },

    /// Internal: print one resolved CLI prompt-shape profile field
    #[command(
        hide = true,
        name = "__prompt-profile",
        about = "Internal: print one resolved CLI prompt-shape profile field",
        long_about = "Internal subcommand used by the bundled sweep.sh helper to read prompt-\
                      shape marker data from the same resolved profile the compiled detectors \
                      use, so the shell and Rust views of a prompt cannot drift (cli-prompt-\
                      profiles capability, D3).\n\n\
                      Prints ONE line for --field: a marker-list field is printed as an \
                      extended-regex alternation (each marker regex-escaped, joined by `|`); \
                      a pattern field is printed as its raw regex source. --all prints every \
                      field in that form, one `<field>=<value>` line each, so the helper \
                      reads a whole profile with one call. Resolves the profile \
                      for --cli (falling back to [orchestrator] cli, then default_cli, then the \
                      embedded Claude Code default) against the config loaded from the CURRENT \
                      WORKING DIRECTORY. Not intended for direct invocation."
    )]
    PromptProfile {
        /// CLI name to resolve the profile for (defaults to the configured session CLI).
        #[arg(
            long,
            value_name = "NAME",
            help = "CLI name to resolve the profile for"
        )]
        cli: Option<String>,

        /// Profile field to print (e.g. `approval_markers`, `option_line_pattern`).
        #[arg(
            long,
            value_name = "FIELD",
            help = "Profile field to print",
            required_unless_present = "all",
            conflicts_with = "all"
        )]
        field: Option<String>,

        /// Print every field, one `<field>=<value>` line each.
        #[arg(long, help = "Print every field, one <field>=<value> line each")]
        all: bool,
    },

    /// Internal: type a message into a coding agent's input and verify it submitted
    #[command(
        hide = true,
        name = "__send",
        about = "Internal: type a message into a coding agent and verify it submitted",
        long_about = "Internal subcommand used by the bundled sweep.sh helper's `tell` verb. \
                      Reads the message from STDIN (never from its arguments), then types it \
                      into the named coding agent's input with the drive loop's \
                      submit-and-verify actuator and that agent's CLI profile: the text, the \
                      CLI's settle delay, a separate Enter, a check that the input emptied, \
                      and a bounded clear + re-type + Enter recovery.\n\n\
                      Prints one line and exits with its status: `delivered` (0), `wedged` \
                      (2) or `refused: <reason>` (3). Refuses, sending nothing, from a linked \
                      worktree, for a target that is not a coding agent in the session \
                      roster, while another sender holds the pane's claim, while the pane \
                      shows a live permission prompt, and for a message over the injected-text \
                      limit. Not intended for direct invocation."
    )]
    Send {
        /// Agent id of the coding agent to type into.
        #[arg(
            long,
            value_name = "ID",
            help = "Agent id of the coding agent to type into"
        )]
        agent: String,
    },

    /// Internal: write one unreviewed conformance fixture case from an agent's screen
    #[command(
        hide = true,
        name = "__capture-fixture",
        about = "Internal: write one unreviewed conformance fixture case from an agent's screen",
        long_about = "Maintainer tool for the CLI support audit. Reads the named agent's screen \
                      the way the drive loop does (or, with --stdin, CLI text such as a version \
                      banner or help output from STDIN), replaces the agent's worktree path and \
                      your home directory with {{WORKTREE_ROOT}} and {{HOME}}, and writes the \
                      case file and its manifest entry into the --out directory with \
                      `reviewed = false` and `expect` pre-filled from git-paw's own reading.\n\n\
                      It never sends input to the agent, never overwrites an existing case, \
                      accepts only kebab-case case names, and writes nowhere but --out. Review \
                      every case before committing it: confirm `expect` states the correct \
                      behaviour and remove any secret or personal data, then set \
                      `reviewed = true`.\n\n\
                      Example:\n  git paw __capture-fixture --agent feat-x --case bash-prompt \
                      --step approval --out tests/fixtures/clis/claude/2.1.340"
    )]
    CaptureFixture {
        /// Agent id whose CLI the case records.
        #[arg(long, value_name = "ID", help = "Agent id whose CLI the case records")]
        agent: String,

        /// Case name: kebab-case, unique in the manifest.
        #[arg(
            long,
            value_name = "NAME",
            help = "Case name: kebab-case, unique in the manifest"
        )]
        case: String,

        /// Lifecycle step id the case is evidence for.
        #[arg(
            long,
            value_name = "STEP",
            help = "Lifecycle step id the case is evidence for (e.g. readiness, approval)"
        )]
        step: String,

        /// Fixture directory to write into (`<binary>/<version>/`).
        #[arg(
            long,
            value_name = "DIR",
            help = "Fixture directory to write into, e.g. tests/fixtures/clis/<binary>/<version>"
        )]
        out: std::path::PathBuf,

        /// Read a text case from STDIN instead of the agent's screen.
        #[arg(
            long,
            help = "Read a text case (version banner, help text) from STDIN instead of the screen"
        )]
        stdin: bool,

        /// CLI version for a new manifest (defaults to the --out directory name).
        #[arg(
            long,
            value_name = "VERSION",
            help = "CLI version for a new manifest (defaults to the --out directory name)"
        )]
        cli_version: Option<String>,
    },

    /// Internal: resolve an agent id to its pane, or a pane index to its agent
    #[command(
        hide = true,
        name = "__pane",
        about = "Internal: resolve an agent id to its pane, or a pane index to its agent",
        long_about = "Internal subcommand used by the bundled sweep.sh helper to resolve the \
                      target of `approve`, `capture` and `tell`. Resolves the session and \
                      roster as `__send` does and applies the same owner rule: the live \
                      surface whose working directory lies in the agent's worktree.\n\n\
                      Prints `<agent_id> <pane_index> <cli>` (the CLI the session \
                      records for the agent) and exits 0, or prints \
                      `refused: <reason>` and exits 3 for an id that is not a roster coding \
                      agent, an agent with no live surface, or a pane no roster agent owns. \
                      Not intended for direct invocation.",
        group = clap::ArgGroup::new("target").required(true).args(["agent", "pane"])
    )]
    Pane {
        /// Agent id to resolve to its pane.
        #[arg(long, value_name = "ID", help = "Agent id to resolve to its pane")]
        agent: Option<String>,

        /// Pane index to resolve to its agent.
        #[arg(long, value_name = "N", help = "Pane index to resolve to its agent")]
        pane: Option<usize>,
    },

    /// Run a delegate profile once, headless, at the repository root
    #[command(
        about = "Run a delegate profile once, headless, at the repository root",
        long_about = "Runs the named delegate profile ([profiles.<name>] with kind = \"delegate\") \
                      once, non-interactively, at the repository's main working tree, and prints \
                      its result: the delegate's standard output, capped at 64 KiB with a line \
                      naming the full run log. Its standard error goes only to the run log.\n\n\
                      The task comes from --task, or from standard input when --task is absent; \
                      it travels on the delegate's standard input, never on its command line, \
                      after the delegate framing and the profile's role skill.\n\n\
                      A delegate runs at its profile's approval level (default manual; full-auto \
                      is refused at config load), with GIT_PAW_DELEGATE set, no broker URL and no \
                      authority credential, and with its CLI's operator isolation. It is refused \
                      from a linked worktree and inside another delegate run. At most four \
                      manual delegate runs run at once; an auto run runs alone. A refused run \
                      fails immediately and is never queued. Every run appends one metadata line \
                      (no task, no result) to .git-paw/logs/delegates/runs.jsonl. Exits 0 only \
                      when the delegate exited 0 within its timeout (timeout_seconds, default \
                      600).\n\n\
                      Examples:\n  \
                      git paw delegate --list\n  \
                      git paw delegate explorer --task \"map the config loader\"\n  \
                      echo \"audit feat/x at abc123, change add-x\" | git paw delegate spec-audit"
    )]
    #[command(group(clap::ArgGroup::new("target").required(true).args(["name", "list"])))]
    Delegate {
        /// The delegate profile to run.
        #[arg(
            value_name = "NAME",
            help = "Delegate profile to run ([profiles.<name>] with kind = \"delegate\")"
        )]
        name: Option<String>,

        /// The task text (read from standard input when absent).
        #[arg(
            long,
            value_name = "TEXT",
            help = "Task for the delegate (read from standard input when absent)"
        )]
        task: Option<String>,

        /// List the configured delegate profiles instead of running one.
        #[arg(
            long,
            conflicts_with_all = ["name", "task"],
            help = "List the configured delegate profiles"
        )]
        list: bool,
    },

    /// Show what each agent did in a session, and when
    #[command(
        about = "Show what each agent did in a session, and when",
        long_about = "Prints a session record's timeline: session start and end, agents attaching \
                      and detaching, broker messages, each agent's commits and its CLI transcript \
                      turns (prompts, assistant messages and tool calls), oldest first. Runs of \
                      identical status heartbeats collapse into one counted line, and text from \
                      agents is stripped of escape and control sequences.\n\n\
                      With no <agent>, the whole session is shown; with one, only that agent's \
                      entries and the session's own. The most recent session record is used \
                      unless --session names another.\n\n\
                      --raw writes an agent's captured terminal output unmodified, escape \
                      sequences included, so it can drive your terminal; pipe it to `less -R` \
                      to view it in colour.\n\n\
                      --cast plays an agent's terminal recording back in your terminal at the \
                      pace it was recorded, through `asciinema play`; asciinema must be on PATH. \
                      The recording is an asciinema v2 .cast file, which any asciinema player \
                      can also play. Captures from before timed recording have no timing; use \
                      --raw for those.\n\n\
                      Examples:\n  \
                      git paw replay\n  \
                      git paw replay feat/add-auth\n  \
                      git paw replay --list\n  \
                      git paw replay --session paw-myproject\n  \
                      git paw replay --json\n  \
                      git paw replay feat/add-auth --raw | less -R\n  \
                      git paw replay feat/add-auth --cast"
    )]
    Replay {
        /// Agent to show: its branch, agent id or capture-file name.
        #[arg(
            help = "Agent to show (branch, agent id or capture-file name); all agents when omitted"
        )]
        agent: Option<String>,

        /// List the session records instead.
        #[arg(long, help = "List the session records, newest first")]
        list: bool,

        /// Session record or session name to replay from (defaults to most recent).
        #[arg(
            long,
            help = "Session record, or session name for its latest record (defaults to most recent)"
        )]
        session: Option<String>,

        /// Print the timeline or the listing as one JSON document.
        #[arg(long, help = "Print the timeline or the --list listing as JSON")]
        json: bool,

        /// Write the agent's captured terminal output unmodified.
        #[arg(
            long,
            requires = "agent",
            conflicts_with_all = ["json", "list"],
            help = "Write the agent's captured terminal output unmodified (escape sequences included)"
        )]
        raw: bool,

        /// Play the agent's terminal recording through `asciinema`.
        #[arg(
            long,
            requires = "agent",
            conflicts_with_all = ["raw", "json", "list"],
            help = "Play the agent's terminal recording at its recorded pace through asciinema"
        )]
        cast: bool,
    },

    /// Report the permission prompts a session escalated for a human decision
    #[command(
        about = "Report the permission prompts a session escalated for a human decision",
        long_about = "Lists the command patterns an unattended run escalated for you to decide, \
                      sorted by how often each came up. These are the prompts your agent CLI \
                      raised and git-paw relayed — git-paw approves none of them itself.\n\n\
                      Each row carries a SUGGEST hint naming which of the agent CLI's OWN \
                      allowlists could absorb the pattern so it stops prompting: the project \
                      allowlist for project-specific scripts and paths, the user allowlist for \
                      general commands like `make <target>`. Acting on it means editing that \
                      CLI's settings — git-paw writes no permission rule. The suggestion is a \
                      hint, not a rule.\n\n\
                      A claude-family worker does not read your user allowlist: it launches \
                      with only the project and local setting sources, so a user rule reaches \
                      it only when its `[clis.<name>]` entry sets `inherit_operator_config = \
                      true`. To stop a worker prompting, put the rule in the project-local \
                      allowlist (`git paw setup-cli` writes it).\n\n\
                      Reads `.git-paw/sessions/<session>.manual-approvals.jsonl`. Defaults to the \
                      active session; pass --session to target another. Recording is controlled by \
                      `[drive] manual_approvals_log` (default on).\n\n\
                      Examples:\n  \
                      git paw approvals\n  \
                      git paw approvals --json\n  \
                      git paw approvals --session paw-myproject\n  \
                      git paw approvals --limit 5"
    )]
    Approvals {
        /// Session to read approvals from (defaults to the active session).
        #[arg(long, help = "Session to read from (defaults to the active session)")]
        session: Option<String>,

        /// Cap the output to the top N patterns by count.
        #[arg(long, help = "Show at most N patterns (top N by count)")]
        limit: Option<usize>,

        /// Emit machine-readable JSON instead of the text table.
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,
    },

    /// Run a Model Context Protocol (MCP) server over stdio
    #[command(
        about = "Run a Model Context Protocol (MCP) server over stdio",
        long_about = "Starts a Model Context Protocol (MCP) server on stdin/stdout so any \
                      MCP-aware client (Claude Desktop, Cursor, ChatGPT Desktop, Windsurf, \
                      VS Code MCP) can query this repository's read-only state: agent \
                      coordination intents/conflicts, governance docs, specs and tasks, \
                      session status and learnings, agent skills, git context, source \
                      browsing (list_files, read_file, search_code over the local working \
                      tree), and the repository's own README and documentation.\n\n\
                      The write surface is bounded: four publish tools for an agent's boot \
                      events, publishing as the calling session only; and, for a server started \
                      in the repository's main working tree only, the session lifecycle tools \
                      (start_session, pause_session, stop_session, purge_session) and the verdict \
                      tools (publish_verified, publish_feedback). A server in an agent's worktree \
                      neither lists nor runs those. Spec authoring (create_spec, \
                      write_spec_artifact) is off by default: it exists only for a server in the \
                      main working tree of a repository whose own .git-paw/config.toml sets \
                      [mcp] allow_repo_writes = true, writes only inside one spec change \
                      directory, and never stages or commits; validate_spec is read-only and \
                      always available.\n\n\
                      The server is client-spawned and one-shot: the MCP client owns the \
                      process lifecycle and the server exits when stdin is closed. It runs \
                      standalone — no tmux session, broker, or orchestrator is required. When a \
                      data source is unavailable (no broker, no session, no governance config) \
                      tools return well-formed empty/null results rather than errors.\n\n\
                      Repository resolution: --repo wins; otherwise the nearest ancestor of the \
                      current directory containing .git is used (worktrees resolve to their own \
                      root). Claude Desktop spawns servers from its app-support directory, so it \
                      MUST pass --repo with an absolute path.\n\n\
                      Claude Desktop config (claude_desktop_config.json):\n\n  \
                      {\n    \
                        \"mcpServers\": {\n      \
                          \"git-paw\": {\n        \
                            \"command\": \"git\",\n        \
                            \"args\": [\"paw\", \"mcp\", \"--repo\", \"/absolute/path/to/your/repo\"]\n      \
                          }\n    \
                        }\n  \
                      }\n\n\
                      Examples:\n  \
                      git paw mcp\n  \
                      git paw mcp --repo /path/to/repo\n  \
                      git paw mcp --repo /path/to/repo --log-file /tmp/git-paw-mcp.log"
    )]
    Mcp {
        /// Repository to operate against, overriding current-directory
        /// discovery. Required for clients that spawn from a fixed directory
        /// (notably Claude Desktop).
        #[arg(
            long,
            value_name = "PATH",
            help = "Repository to serve (overrides current-directory discovery; required for Claude Desktop)"
        )]
        repo: Option<PathBuf>,

        /// Write tracing output to this file in addition to stderr (off by
        /// default). Stdout always stays reserved for the JSON-RPC stream.
        #[arg(
            long,
            value_name = "PATH",
            help = "Also write tracing output to this file (stderr is always used)"
        )]
        log_file: Option<PathBuf>,
    },

    /// Diagnose the environment, configuration, and repository state
    #[command(
        about = "Diagnose the environment, configuration, and repository state",
        long_about = "Runs preflight checks and prints a grouped report answering \
                      \"why won't it launch?\". Checks are grouped under Environment, CLIs, \
                      Config, Spec system, Bundled scripts, Broker, Coordination, Session, and \
                      Hygiene; each one reports \u{2713} (pass), \u{26a0} (warning), \u{2717} \
                      (failure), or \u{25cb} (skipped: not evaluated, because the \
                      configuration could not be loaded or an observation could not be \
                      made), and every non-\u{2713} check prints an actionable remedy. A \
                      \u{25cb} check never changes the exit code.\n\n\
                      Doctor diagnoses the environment; to validate the configuration files \
                      themselves, run `git paw config check`.\n\n\
                      The Session group reconciles the repository's session record with what \
                      is actually running: a terminal session that is gone, exited agent \
                      CLIs, missing or untracked worktrees, stale worktree registrations, an \
                      unreachable or foreign broker, a stale discovery file, leftover temp \
                      files, and a session file from a newer git-paw.\n\n\
                      Without `--fix`, doctor writes nothing: no file, config, session, or \
                      other persistent state is created, modified, or deleted. `--fix` \
                      repairs only git-paw's own session records \u{2014} it marks a session \
                      whose terminal is gone as stopped (so `git paw start` recovers it), \
                      drops the record entries of worktrees deleted by hand once the session \
                      is down, rewrites the discovery file of a live session, runs \
                      `git worktree prune` only when every registration it would remove is \
                      git-paw's, and deletes leftover session temp files. It never deletes a \
                      worktree or branch, never starts, stops, or signals a process, and \
                      never edits configuration. It prints each repair, re-checks the \
                      Session group, and exits from the re-check.\n\n\
                      Exits non-zero when any check is \u{2717}, and zero when the worst status \
                      is \u{26a0} or better \u{2014} so it works as a pre-launch or CI gate that \
                      blocks only on true blockers. `--json` emits the same checks as one \
                      machine-readable document with an identical exit-code contract, plus a \
                      `repairs` array under `--fix`.\n\n\
                      `--live` adds a Live-smoke group that runs the full session lifecycle \
                      (start \u{2192} add \u{2192} remove \u{2192} stop) against an isolated \
                      throwaway repository and a dummy CLI \u{2014} the same harness the \
                      internal `git paw selftest` drives \u{2014} so static preflight and live \
                      smoke sit under one diagnostic surface. It is slower and writes only \
                      inside its own `.git-paw/tmp/` sandbox, which it removes again \
                      afterwards.\n\n\
                      `--live --cli <NAME>` (repeatable) also launches each named AI CLI, \
                      one at a time, in a throwaway repository under `.git-paw/tmp/` on a \
                      private tmux server: at `manual`, with no boot block and no prompt, so \
                      no model turn runs. It reads the CLI's version, runs the launch gate, \
                      checks the CLI reads as alive while running and as gone after an \
                      interrupt and end-of-input, then removes what it created. The CLI runs \
                      with your environment and may write its own state (history, trust \
                      records); plain `--live` launches no AI CLI.\n\n\
                      Examples:\n  \
                      git paw doctor\n  \
                      git paw doctor --fix\n  \
                      git paw doctor --json\n  \
                      git paw doctor --live\n  \
                      git paw doctor --live --cli claude"
    )]
    Doctor {
        /// Emit machine-readable JSON instead of the grouped report.
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,

        /// Also run the live session-lifecycle smoke check.
        #[arg(
            long,
            help = "Also run the live session-lifecycle smoke check (slower; needs tmux)"
        )]
        live: bool,

        /// Also launch this AI CLI in the live smoke (repeatable; needs --live).
        #[arg(
            long = "cli",
            value_name = "NAME",
            requires = "live",
            help = "With --live, also launch this AI CLI at manual in a throwaway repository \
                    and check its version, readiness, liveness and exit (repeatable; runs the \
                    CLI with your environment, so it may write its own state)"
        )]
        cli: Vec<String>,

        /// Repair git-paw's own session records.
        #[arg(
            long,
            help = "Repair git-paw's own session records (session file, discovery file, stale \
                    git-paw worktree registrations, leftover temp files); never deletes \
                    worktrees or branches or touches processes"
        )]
        fix: bool,
    },

    /// Validate git-paw's configuration files
    #[command(
        about = "Validate git-paw's configuration files",
        long_about = "Configuration-file commands. `git paw config check` validates the global \
                      and the repository config files; `git paw config migrate` rewrites a \
                      version-1 file in the version-2 layout; `git paw doctor` diagnoses the \
                      environment.\n\n\
                      Examples:\n  \
                      git paw config check\n  \
                      git paw config check --strict --json\n  \
                      git paw config migrate --dry-run"
    )]
    Config {
        /// The config action to run.
        #[command(subcommand)]
        action: ConfigAction,
    },

    /// Print a shell completion script to stdout
    #[command(
        about = "Print a shell completion script to stdout",
        long_about = "Generates a completion script for the given shell from the clap command \
                      definition and prints it to stdout, for installation through the \
                      shell's standard completion mechanism.\n\n\
                      Examples:\n  \
                      git paw completions bash > /etc/bash_completion.d/git-paw\n  \
                      git paw completions zsh > \"${fpath[1]}/_git-paw\"\n  \
                      git paw completions fish > ~/.config/fish/completions/git-paw.fish"
    )]
    Completions {
        /// Shell to generate the completion script for.
        #[arg(value_enum, help = "Shell to generate completions for")]
        shell: clap_complete::Shell,
    },

    /// Run an isolated end-to-end session-lifecycle smoke check (internal; the live arm of `doctor`)
    #[command(
        hide = true,
        about = "Run an isolated end-to-end session-lifecycle smoke check",
        long_about = "Exercises the full session lifecycle (start \u{2192} add \u{2192} remove \u{2192} \
                      stop) against a throwaway repository and a dummy CLI, then reports a single \
                      pass/fail verdict. No real AI CLI backend (LLM) and no interactive terminal \
                      are required.\n\n\
                      The harness isolates every external resource so it never disturbs your live \
                      work: a private tmux socket (it does not touch your default tmux socket), an \
                      OS-assigned ephemeral broker port, an isolated HOME (your real sessions \
                      directory is untouched), and a throwaway git repository under .git-paw/tmp/. \
                      The session boots in detached mode with a dummy CLI (`cat`) in place of a \
                      real agent CLI, so no LLM process is spawned. All artifacts are cleaned up \
                      on both the success and failure paths.\n\n\
                      Exits 0 when the lifecycle completes (printing `selftest passed`), or skips \
                      with a message and exits 0 when tmux is unavailable. Exits non-zero and \
                      names the failing step only on an actual lifecycle failure.\n\n\
                      This is an internal diagnostic (hidden from the command list) \u{2014} the live \
                      smoke-test arm of `git paw doctor`, whose static preflight checks it \
                      complements.\n\n\
                      Example:\n  git paw selftest"
    )]
    Selftest,
}

/// `git paw config` actions.
#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// Validate every config file without changing it
    #[command(
        about = "Validate every config file without changing it",
        long_about = "Validates the global config (~/.config/git-paw/config.toml on Linux, \
                      ~/Library/Application Support/git-paw/config.toml on macOS) and the \
                      repository's .git-paw/config.toml, each on its own and without merging \
                      them, and lists every finding with its file, key, severity and remedy. \
                      A missing file is reported, not flagged. No file is ever created, \
                      modified or deleted.\n\n\
                      Errors: TOML syntax and type errors (with line and column), values \
                      git-paw rejects when loading, and config versions this git-paw cannot \
                      read. Warnings: keys git-paw does not recognise, deprecated tables, a \
                      default_cli or default_spec_cli that is neither built in nor defined \
                      under [clis], and [worktree.ports] stride problems.\n\n\
                      `config check` validates the configuration files; `git paw doctor` \
                      diagnoses the environment (tools, CLIs, broker, scripts) and runs the \
                      same validator for its Config group. `config check` needs no tmux and \
                      no installed CLI, so it is safe to run in CI.\n\n\
                      Exits 1 when any file has an error finding, and 0 otherwise; with \
                      --strict a warning also exits 1. --json prints one document even when \
                      it reports errors.\n\n\
                      Examples:\n  \
                      git paw config check\n  \
                      git paw config check --strict\n  \
                      git paw config check --json"
    )]
    Check {
        /// Exit non-zero on warnings too.
        #[arg(long, help = "Exit 1 when any warning is found, not only on errors")]
        strict: bool,

        /// Emit machine-readable JSON.
        #[arg(long, help = "Emit machine-readable JSON")]
        json: bool,
    },

    /// Rewrite a version-1 config file in the version-2 layout
    #[command(
        about = "Rewrite a version-1 config file in the version-2 layout",
        long_about = "Rewrites a config file that declares `version = 1`, or no version, in the \
                      version-2 layout: each [supervisor] key moves to default_mode, \
                      [orchestrator], [orchestrator.gates], [workers] or [drive]; the \
                      deprecated [supervisor.auto_approve] and [supervisor.common_dev_allowlist] \
                      tables are dropped; an approval value \"auto\" is written as \
                      \"accept-edits\", which is what version 1 meant by it; [dashboard] \
                      enabled = true is written where version 1 implied it; and `version = 2` \
                      is set. The rewritten file loads to the same configuration. Comments, \
                      blank lines and the order of untouched keys are kept.\n\n\
                      By default it migrates the repository's .git-paw/config.toml. --path \
                      names another file, such as the user-level config \
                      (~/.config/git-paw/config.toml on Linux, ~/Library/Application \
                      Support/git-paw/config.toml on macOS).\n\n\
                      A file that already declares `version = 2` is left as it is. Exits 0 \
                      when the file was migrated or there was nothing to do, and 1, writing \
                      nothing, when the file is missing, does not parse, declares a version \
                      this git-paw cannot read, sets a version-1 key together with its \
                      version-2 key, or has [supervisor] in a version-2 file.\n\n\
                      Examples:\n  \
                      git paw config migrate --dry-run\n  \
                      git paw config migrate\n  \
                      git paw config migrate --path ~/.config/git-paw/config.toml"
    )]
    Migrate {
        /// Print the change as a diff and write nothing.
        #[arg(
            long,
            help = "Print the change as a unified diff and write nothing; same exit codes"
        )]
        dry_run: bool,

        /// The file to migrate instead of the repository's config.
        #[arg(
            long,
            value_name = "FILE",
            help = "Migrate this file instead of the repository's .git-paw/config.toml, \
                    e.g. the user-level config"
        )]
        path: Option<PathBuf>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    /// Helper: parse args as if running `git-paw <args>`.
    fn parse(args: &[&str]) -> Cli {
        let mut full = vec!["git-paw"];
        full.extend(args);
        Cli::try_parse_from(full).expect("failed to parse")
    }

    // -- Default subcommand --

    #[test]
    fn no_args_defaults_to_none_command() {
        let cli = parse(&[]);
        assert!(
            cli.command.is_none(),
            "no args should yield None (handled as Start in main)"
        );
    }

    // -- Start subcommand --

    /// Parsed `Command::Start` fields, mirrored so a single table can assert
    /// the full flag surface per row. `Default` is the no-flag baseline; each
    /// row overrides only the fields its args set, so the full-struct compare
    /// also pins every unset flag at its default (the "flag X defaults to
    /// false/None" cases).
    #[derive(Debug, Default, PartialEq)]
    #[allow(clippy::struct_excessive_bools)]
    struct StartFields {
        cli: Option<String>,
        branches: Option<Vec<String>>,
        from_all_specs: bool,
        specs: Option<Vec<String>>,
        specs_format: Option<SpecsFormat>,
        dry_run: bool,
        preset: Option<String>,
        coordinated: bool,
        bare: bool,
        force: bool,
        no_rebase: bool,
        unattended: bool,
        dashboard: bool,
    }

    fn start_fields(args: &[&str]) -> StartFields {
        match parse(args).command.unwrap() {
            Command::Start {
                cli,
                branches,
                from_all_specs,
                specs,
                specs_format,
                dry_run,
                preset,
                coordinated,
                bare,
                force,
                no_rebase,
                unattended,
                dashboard,
                ..
            } => StartFields {
                cli,
                branches,
                from_all_specs,
                specs,
                specs_format,
                dry_run,
                preset,
                coordinated,
                bare,
                force,
                no_rebase,
                unattended,
                dashboard,
            },
            other => panic!("expected Start, got {other:?}"),
        }
    }

    fn strs(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    /// One row per `git paw start` flag / flag-combo -> the fully-parsed
    /// `Command::Start` field set. Because the compare is full-struct, an unset
    /// flag is asserted at its default on every row that omits it.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn start_flag_combinations_parse_to_expected_fields() {
        for (args, expected) in [
            (vec!["start"], StartFields::default()),
            (
                vec!["start", "--cli", "claude"],
                StartFields {
                    cli: Some("claude".to_string()),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--unattended"],
                StartFields {
                    unattended: true,
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--unattended", "--from-specs", "--cli", "claude"],
                StartFields {
                    unattended: true,
                    from_all_specs: true,
                    cli: Some("claude".to_string()),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--from-all-specs"],
                StartFields {
                    from_all_specs: true,
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--specs"],
                StartFields {
                    specs: Some(vec![]),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--specs", "add-auth"],
                StartFields {
                    specs: Some(strs(&["add-auth"])),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--specs", "add-auth,fix-session"],
                StartFields {
                    specs: Some(strs(&["add-auth", "fix-session"])),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--specs", "add-auth,fix-session,add-logging"],
                StartFields {
                    specs: Some(strs(&["add-auth", "fix-session", "add-logging"])),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--from-all-specs", "--supervisor"],
                StartFields {
                    from_all_specs: true,
                    coordinated: true,
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--supervisor"],
                StartFields {
                    coordinated: true,
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--coordinated"],
                StartFields {
                    coordinated: true,
                    ..Default::default()
                },
            ),
            (
                vec![
                    "start",
                    "--coordinated",
                    "--cli",
                    "claude",
                    "--branches",
                    "feat/a,feat/b",
                ],
                StartFields {
                    coordinated: true,
                    cli: Some("claude".to_string()),
                    branches: Some(strs(&["feat/a", "feat/b"])),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--no-rebase", "--coordinated", "--from-all-specs"],
                StartFields {
                    no_rebase: true,
                    coordinated: true,
                    from_all_specs: true,
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--bare"],
                StartFields {
                    bare: true,
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--coordinated", "--dashboard"],
                StartFields {
                    coordinated: true,
                    dashboard: true,
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--bare", "--dashboard", "--branches", "feat/a"],
                StartFields {
                    bare: true,
                    dashboard: true,
                    branches: Some(strs(&["feat/a"])),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--unattended", "--dashboard", "--from-all-specs"],
                StartFields {
                    unattended: true,
                    dashboard: true,
                    from_all_specs: true,
                    ..Default::default()
                },
            ),
            (
                vec![
                    "start",
                    "--bare",
                    "--cli",
                    "claude",
                    "--branches",
                    "feat/a,feat/b",
                ],
                StartFields {
                    bare: true,
                    cli: Some("claude".to_string()),
                    branches: Some(strs(&["feat/a", "feat/b"])),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--branches", "feat/a,feat/b,fix/c"],
                StartFields {
                    branches: Some(strs(&["feat/a", "feat/b", "fix/c"])),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--dry-run"],
                StartFields {
                    dry_run: true,
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--preset", "backend"],
                StartFields {
                    preset: Some("backend".to_string()),
                    ..Default::default()
                },
            ),
            (
                vec![
                    "start",
                    "--supervisor",
                    "--cli",
                    "claude",
                    "--branches",
                    "feat/a,feat/b",
                ],
                StartFields {
                    coordinated: true,
                    cli: Some("claude".to_string()),
                    branches: Some(strs(&["feat/a", "feat/b"])),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--from-specs", "--specs-format", "speckit"],
                StartFields {
                    from_all_specs: true,
                    specs_format: Some(SpecsFormat::Speckit),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--from-specs", "--specs-format", "superpowers"],
                StartFields {
                    from_all_specs: true,
                    specs_format: Some(SpecsFormat::Superpowers),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--from-specs", "--specs-format", "openspec"],
                StartFields {
                    from_all_specs: true,
                    specs_format: Some(SpecsFormat::Openspec),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--from-specs", "--specs-format", "markdown"],
                StartFields {
                    from_all_specs: true,
                    specs_format: Some(SpecsFormat::Markdown),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--no-supervisor"],
                StartFields {
                    bare: true,
                    ..Default::default()
                },
            ),
            (
                vec![
                    "start",
                    "--no-supervisor",
                    "--cli",
                    "claude",
                    "--branches",
                    "feat/a,feat/b",
                ],
                StartFields {
                    bare: true,
                    cli: Some("claude".to_string()),
                    branches: Some(strs(&["feat/a", "feat/b"])),
                    ..Default::default()
                },
            ),
            (
                vec![
                    "start",
                    "--cli",
                    "gemini",
                    "--branches",
                    "a,b",
                    "--dry-run",
                    "--preset",
                    "dev",
                ],
                StartFields {
                    cli: Some("gemini".to_string()),
                    branches: Some(strs(&["a", "b"])),
                    dry_run: true,
                    preset: Some("dev".to_string()),
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--no-rebase"],
                StartFields {
                    no_rebase: true,
                    ..Default::default()
                },
            ),
            (
                vec!["start", "--no-rebase", "--supervisor"],
                StartFields {
                    no_rebase: true,
                    coordinated: true,
                    ..Default::default()
                },
            ),
        ] {
            assert_eq!(start_fields(&args), expected, "args: {args:?}");
        }
    }

    /// Spec scenario "--dashboard appears in help output" (`cli-parsing`).
    #[test]
    fn start_help_describes_dashboard_as_the_usage_view_needing_the_broker() {
        let err = Cli::try_parse_from(["git-paw", "start", "--help"])
            .expect_err("--help exits via Err(DisplayHelp)");
        let help = err
            .to_string()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let Some((_, rest)) = help.split_once("--dashboard ") else {
            panic!("start --help must list --dashboard; got: {help}");
        };
        let entry = rest.split(" --").next().unwrap_or_default();
        assert!(entry.contains("usage-and-events dashboard"), "{entry}");
        assert!(entry.contains("needs the broker"), "{entry}");
    }

    // -- Task 1.3 / cli-parsing: --unattended flag --

    /// Spec scenario "--unattended appears in help output" (`cli-parsing`):
    /// the help must describe driving the wave and ESCALATING prompts, and
    /// must not claim it auto-approves anything — a user who reads the old
    /// wording would leave a run unattended expecting prompts to clear
    /// themselves.
    #[test]
    fn start_help_describes_unattended_as_escalating_not_approving() {
        let err = Cli::try_parse_from(["git-paw", "start", "--help"])
            .expect_err("--help exits via Err(DisplayHelp)");
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();

        assert!(
            help.contains("--unattended"),
            "start --help must surface --unattended; got: {help}"
        );
        let lower = help.to_lowercase();
        assert!(
            lower.contains("escalate"),
            "the help must say it escalates prompts; got: {help}"
        );
        for claim in ["auto-approve", "auto approve", "approve safe"] {
            assert!(
                !lower.contains(claim),
                "the help must not claim it approves anything ({claim:?}); got: {help}"
            );
        }
    }

    /// Scenarios "--unattended with --no-supervisor is rejected" and its
    /// `--bare` form: the parse error names both flags under any spelling.
    #[test]
    fn start_unattended_with_bare_is_rejected_under_either_spelling() {
        for bare in ["--bare", "--no-supervisor"] {
            let result = Cli::try_parse_from(["git-paw", "start", "--unattended", bare]);
            let msg = result
                .expect_err("--unattended and --bare express opposing intents")
                .to_string();
            assert!(
                msg.contains("--unattended") && msg.contains("--bare"),
                "the parse error should name both conflicting flags; got: {msg}"
            );
        }
    }

    #[test]
    fn start_with_from_specs_alias_parses_identically_to_from_all_specs() {
        let alias_args = parse(&["start", "--from-specs"]);
        let canonical_args = parse(&["start", "--from-all-specs"]);
        match (alias_args.command.unwrap(), canonical_args.command.unwrap()) {
            (
                Command::Start {
                    from_all_specs: a_all,
                    specs: a_specs,
                    coordinated: a_sup,
                    ..
                },
                Command::Start {
                    from_all_specs: c_all,
                    specs: c_specs,
                    coordinated: c_sup,
                    ..
                },
            ) => {
                assert_eq!(a_all, c_all);
                assert_eq!(a_specs, c_specs);
                assert_eq!(a_sup, c_sup);
                assert!(a_all);
            }
            other => panic!("expected two Start variants, got {other:?}"),
        }
    }

    #[test]
    fn start_with_from_all_specs_and_specs_is_rejected() {
        let result = Cli::try_parse_from([
            "git-paw",
            "start",
            "--from-all-specs",
            "--specs",
            "add-auth",
        ]);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(err.contains("--from-all-specs"), "got: {err}");
        assert!(err.contains("--specs"), "got: {err}");
    }

    #[test]
    fn start_with_from_specs_alias_and_specs_is_rejected() {
        let result =
            Cli::try_parse_from(["git-paw", "start", "--from-specs", "--specs", "add-auth"]);
        assert!(result.is_err());
    }

    #[test]
    fn start_help_contains_from_all_specs_and_specs_but_not_alias() {
        let result = Cli::try_parse_from(["git-paw", "start", "--help"]);
        let err = result.unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();
        assert!(
            help.contains("--from-all-specs"),
            "start --help should contain --from-all-specs; got: {help}"
        );
        assert!(
            help.contains("--specs"),
            "start --help should contain --specs; got: {help}"
        );
        assert!(
            !help.contains("--from-specs"),
            "start --help should NOT contain hidden alias --from-specs; got: {help}"
        );
    }

    // -- --specs-format flag --

    #[test]
    fn specs_format_superpowers_maps_to_backend_string() {
        assert_eq!(SpecsFormat::Superpowers.as_str(), "superpowers");
    }

    /// Standing guard (spec-traceability-audit C7): every `SpecsFormat` variant's
    /// wire string appears in the `--specs-format` `--help`, so a new backend
    /// can't ship without being surfaced (caught `superpowers` missing).
    #[test]
    fn specs_format_help_lists_every_variant() {
        use clap::CommandFactory;
        let cmd = Cli::command();
        let start = cmd
            .find_subcommand("start")
            .expect("start subcommand exists");
        let arg = start
            .get_arguments()
            .find(|a| a.get_id().as_str() == "specs_format")
            .expect("start has a --specs-format argument");
        let help = arg
            .get_help()
            .map(std::string::ToString::to_string)
            .unwrap_or_default();
        for variant in [
            SpecsFormat::Openspec,
            SpecsFormat::Markdown,
            SpecsFormat::Speckit,
            SpecsFormat::Superpowers,
        ] {
            assert!(
                help.contains(variant.as_str()),
                "--specs-format help must list `{}`; got: {help}",
                variant.as_str()
            );
        }
    }

    #[test]
    fn start_rejects_unknown_specs_format() {
        let result = Cli::try_parse_from([
            "git-paw",
            "start",
            "--from-specs",
            "--specs-format",
            "unknown-value",
        ]);
        assert!(result.is_err(), "unknown value should be rejected");
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("openspec") && err.contains("markdown") && err.contains("speckit"),
            "error should list all three valid values, got: {err}"
        );
    }

    #[test]
    fn specs_format_as_str_matches_backend_names() {
        assert_eq!(SpecsFormat::Openspec.as_str(), "openspec");
        assert_eq!(SpecsFormat::Markdown.as_str(), "markdown");
        assert_eq!(SpecsFormat::Speckit.as_str(), "speckit");
    }

    // -- --coordinated / --bare and their deprecated aliases --

    /// Scenario "Both flags together are rejected", under every spelling and
    /// in either order.
    #[test]
    fn start_with_coordinated_and_bare_is_rejected_under_any_spelling() {
        for coordinated in ["--coordinated", "--supervisor"] {
            for bare in ["--bare", "--no-supervisor"] {
                for args in [[coordinated, bare], [bare, coordinated]] {
                    let msg = Cli::try_parse_from(["git-paw", "start", args[0], args[1]])
                        .expect_err("the two modes conflict")
                        .to_string();
                    assert!(
                        msg.contains("--coordinated") && msg.contains("--bare"),
                        "error should mention both flags for {args:?}, got: {msg}"
                    );
                }
            }
        }
    }

    /// Scenario "An alias parses like its flag": each deprecated spelling
    /// yields the same `Command::Start` as the canonical flag.
    #[test]
    fn deprecated_mode_aliases_parse_equal_to_the_canonical_flags() {
        for (alias, canonical) in [
            ("--supervisor", "--coordinated"),
            ("--no-supervisor", "--bare"),
        ] {
            assert_eq!(
                start_fields(&["start", alias, "--cli", "claude"]),
                start_fields(&["start", canonical, "--cli", "claude"]),
                "{alias}"
            );
        }
    }

    // -- Add subcommand --

    #[test]
    fn add_with_branch_only() {
        let cli = parse(&["add", "feat/new"]);
        match cli.command.unwrap() {
            Command::Add {
                branch,
                cli,
                from_spec,
                no_rebase,
                ..
            } => {
                assert_eq!(branch.as_deref(), Some("feat/new"));
                assert!(cli.is_none());
                assert!(from_spec.is_none());
                assert!(!no_rebase, "add without --no-rebase parses no_rebase false");
            }
            other => panic!("expected Add, got {other:?}"),
        }
    }

    #[test]
    fn add_dry_run_parses() {
        for (args, branch, from_spec, dry_run) in [
            (
                &["add", "feat/x", "--dry-run"][..],
                Some("feat/x"),
                None,
                true,
            ),
            (&["add", "feat/x"][..], Some("feat/x"), None, false),
            (
                &["add", "--from-spec", "add-export", "--dry-run"][..],
                None,
                Some("add-export"),
                true,
            ),
        ] {
            match parse(args).command.unwrap() {
                Command::Add {
                    branch: b,
                    from_spec: f,
                    dry_run: d,
                    ..
                } => {
                    assert_eq!(b.as_deref(), branch, "{args:?}");
                    assert_eq!(f.as_deref(), from_spec, "{args:?}");
                    assert_eq!(d, dry_run, "{args:?}");
                }
                other => panic!("expected Add for {args:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn add_no_rebase_parses_with_cli() {
        let cli = parse(&["add", "feat/x", "--no-rebase", "--cli", "my-agent"]);
        match cli.command.unwrap() {
            Command::Add { no_rebase, cli, .. } => {
                assert!(no_rebase);
                assert_eq!(cli.as_deref(), Some("my-agent"));
            }
            other => panic!("expected Add, got {other:?}"),
        }
    }

    #[test]
    fn add_no_rebase_combines_with_from_spec() {
        let cli = parse(&["add", "--from-spec", "add-export", "--no-rebase"]);
        match cli.command.unwrap() {
            Command::Add {
                no_rebase,
                from_spec,
                ..
            } => {
                assert!(no_rebase);
                assert_eq!(from_spec.as_deref(), Some("add-export"));
            }
            other => panic!("expected Add, got {other:?}"),
        }
    }

    #[test]
    fn add_with_branch_and_cli() {
        let cli = parse(&["add", "feat/x", "--cli", "codex"]);
        match cli.command.unwrap() {
            Command::Add { branch, cli, .. } => {
                assert_eq!(branch.as_deref(), Some("feat/x"));
                assert_eq!(cli.as_deref(), Some("codex"));
            }
            other => panic!("expected Add, got {other:?}"),
        }
    }

    #[test]
    fn add_with_from_spec_only_needs_no_branch() {
        let cli = parse(&["add", "--from-spec", "add-export"]);
        match cli.command.unwrap() {
            Command::Add {
                branch, from_spec, ..
            } => {
                assert!(branch.is_none());
                assert_eq!(from_spec.as_deref(), Some("add-export"));
            }
            other => panic!("expected Add, got {other:?}"),
        }
    }

    #[test]
    fn add_with_no_branch_and_no_from_spec_is_rejected() {
        let result = Cli::try_parse_from(["git-paw", "add"]);
        assert!(
            result.is_err(),
            "add requires either a branch or --from-spec"
        );
    }

    #[test]
    fn add_with_branch_and_from_spec_is_rejected() {
        let result = Cli::try_parse_from(["git-paw", "add", "feat/x", "--from-spec", "change"]);
        assert!(
            result.is_err(),
            "branch and --from-spec are mutually exclusive"
        );
    }

    // -- Finish subcommand --

    #[test]
    fn finish_parses_branch_target_and_policy_flags() {
        // (args, --into, --merge-commit, --ff-only, --json)
        type Case<'a> = (&'a [&'a str], Option<&'a str>, bool, bool, bool);
        let cases: &[Case] = &[
            (&["finish", "feat/x"], None, false, false, false),
            (
                &["finish", "feat/x", "--into", "pr/x"],
                Some("pr/x"),
                false,
                false,
                false,
            ),
            (
                &["finish", "feat/x", "--merge-commit"],
                None,
                true,
                false,
                false,
            ),
            (
                &["finish", "feat/x", "--ff-only", "--json"],
                None,
                false,
                true,
                true,
            ),
        ];
        for (args, want_into, want_merge, want_ff, want_json) in cases {
            match parse(args).command.unwrap() {
                Command::Finish {
                    branches,
                    verified,
                    rebase,
                    into,
                    merge_commit,
                    ff_only,
                    json,
                } => {
                    assert_eq!(branches, vec!["feat/x".to_string()], "{args:?}");
                    assert!(!verified && !rebase, "{args:?}");
                    assert_eq!(into.as_deref(), *want_into, "{args:?}");
                    assert_eq!(merge_commit, *want_merge, "{args:?}");
                    assert_eq!(ff_only, *want_ff, "{args:?}");
                    assert_eq!(json, *want_json, "{args:?}");
                }
                other => panic!("expected Finish, got {other:?}"),
            }
        }
    }

    /// `git-branch-finish` scenario "Conflicting policy flags are rejected".
    #[test]
    fn finish_rejects_both_policy_flags() {
        let err =
            Cli::try_parse_from(["git-paw", "finish", "feat/x", "--merge-commit", "--ff-only"])
                .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn finish_requires_a_branch() {
        assert!(Cli::try_parse_from(["git-paw", "finish"]).is_err());
    }

    /// `git-branch-finish` "Finish integrates an ordered queue of branches":
    /// branch names keep their order; `--verified` replaces them.
    #[test]
    fn finish_parses_a_queue_and_the_queue_flags() {
        match parse(&["finish", "--rebase", "feat/b", "feat/a", "feat/c"])
            .command
            .unwrap()
        {
            Command::Finish {
                branches,
                verified,
                rebase,
                ..
            } => {
                assert_eq!(branches, vec!["feat/b", "feat/a", "feat/c"]);
                assert!(rebase && !verified);
            }
            other => panic!("expected Finish, got {other:?}"),
        }
        match parse(&["finish", "--verified", "--rebase"])
            .command
            .unwrap()
        {
            Command::Finish {
                branches,
                verified,
                rebase,
                ..
            } => {
                assert!(branches.is_empty());
                assert!(verified && rebase);
            }
            other => panic!("expected Finish, got {other:?}"),
        }
    }

    /// `git-branch-finish` "Finish integrates an ordered queue of branches":
    /// `--verified` with branch names is a usage error.
    #[test]
    fn finish_rejects_verified_with_branch_names() {
        let err = Cli::try_parse_from(["git-paw", "finish", "--verified", "feat/x"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    // -- Remove subcommand --

    #[test]
    fn remove_with_branch_only() {
        let cli = parse(&["remove", "feat/done"]);
        match cli.command.unwrap() {
            Command::Remove {
                branch,
                keep_worktree,
                force,
                ..
            } => {
                assert_eq!(branch, "feat/done");
                assert!(!keep_worktree);
                assert!(!force);
            }
            other => panic!("expected Remove, got {other:?}"),
        }
    }

    #[test]
    fn remove_with_keep_worktree_and_force() {
        let cli = parse(&["remove", "feat/x", "--keep-worktree", "--force"]);
        match cli.command.unwrap() {
            Command::Remove {
                keep_worktree,
                force,
                ..
            } => {
                assert!(keep_worktree);
                assert!(force);
            }
            other => panic!("expected Remove, got {other:?}"),
        }
    }

    #[test]
    fn remove_without_branch_is_rejected() {
        let result = Cli::try_parse_from(["git-paw", "remove"]);
        assert!(result.is_err(), "remove requires a branch");
    }

    // -- Pause subcommand --

    #[test]
    fn pause_parses() {
        let cli = parse(&["pause"]);
        assert!(matches!(cli.command.unwrap(), Command::Pause));
    }

    #[test]
    fn pause_help_mentions_ram_tradeoff() {
        let result = Cli::try_parse_from(["git-paw", "pause", "--help"]);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();
        assert!(
            help.to_lowercase().contains("ram"),
            "pause --help should mention RAM tradeoff, got: {help}"
        );
        assert!(
            help.contains("stop"),
            "pause --help should cross-reference stop, got: {help}"
        );
    }

    #[test]
    fn pause_rejects_unknown_flags() {
        let result = Cli::try_parse_from(["git-paw", "pause", "--anything"]);
        assert!(result.is_err(), "pause should reject unknown flags");
    }

    // -- Attach subcommand --

    #[test]
    fn attach_parses() {
        let cli = parse(&["attach"]);
        assert!(matches!(cli.command.unwrap(), Command::Attach));
    }

    #[test]
    fn attach_rejects_unknown_flags() {
        let result = Cli::try_parse_from(["git-paw", "attach", "--anything"]);
        assert!(result.is_err(), "attach should reject unknown flags");
    }

    #[test]
    fn attach_help_describes_reattach_and_cross_references_start() {
        let result = Cli::try_parse_from(["git-paw", "attach", "--help"]);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();
        assert!(
            help.to_lowercase().contains("reattach"),
            "attach --help should describe reattaching, got: {help}"
        );
        assert!(
            help.contains("git paw start"),
            "attach --help should cross-reference start, got: {help}"
        );
    }

    // -- Stop subcommand --

    #[test]
    fn stop_parses() {
        match parse(&["stop"]).command.unwrap() {
            Command::Stop => {}
            other => panic!("expected Stop, got {other:?}"),
        }
    }

    #[test]
    fn stop_rejects_force_flag() {
        let result = Cli::try_parse_from(["git-paw", "stop", "--force"]);
        assert!(result.is_err(), "stop --force should be rejected");
        let err = result.unwrap_err();
        let err_msg = err.to_string();
        assert!(
            err_msg.contains("unexpected argument '--force'"),
            "error message: {err_msg}"
        );
    }

    // -- Forget subcommand --

    #[test]
    fn forget_parses() {
        match parse(&["forget"]).command.unwrap() {
            Command::Forget => {}
            other => panic!("expected Forget, got {other:?}"),
        }
    }

    #[test]
    fn forget_rejects_force_flag() {
        let err = Cli::try_parse_from(["git-paw", "forget", "--force"]).unwrap_err();
        assert!(
            err.to_string().contains("unexpected argument '--force'"),
            "error message: {err}"
        );
    }

    #[test]
    fn forget_help_says_what_it_keeps() {
        let err = Cli::try_parse_from(["git-paw", "forget", "--help"]).unwrap_err();
        let help = err.to_string();
        assert!(help.contains("No worktree or branch is deleted"), "{help}");
        assert!(help.contains("git paw stop"), "{help}");
        assert!(help.contains("git paw remove"), "{help}");
    }

    // -- Purge subcommand --

    /// One row per `git paw purge` flag-combo -> the parsed `force` / `stale`
    /// / `all_repos` flags.
    #[test]
    fn purge_flag_combinations_parse() {
        for (args, expected_force, expected_stale, expected_all_repos) in [
            (vec!["purge"], false, false, false),
            (vec!["purge", "--force"], true, false, false),
            (vec!["purge", "--stale"], false, true, false),
            (vec!["purge", "--stale", "--force"], true, true, false),
            (vec!["purge", "--stale", "--all-repos"], false, true, true),
            (
                vec!["purge", "--stale", "--all-repos", "--force"],
                true,
                true,
                true,
            ),
        ] {
            match parse(&args).command.unwrap() {
                Command::Purge {
                    force,
                    stale,
                    all_repos,
                } => {
                    assert_eq!(force, expected_force, "force for {args:?}");
                    assert_eq!(stale, expected_stale, "stale for {args:?}");
                    assert_eq!(all_repos, expected_all_repos, "all_repos for {args:?}");
                }
                other => panic!("expected Purge, got {other:?}"),
            }
        }
    }

    #[test]
    fn purge_all_repos_without_stale_is_rejected() {
        let result = Cli::try_parse_from(["git-paw", "purge", "--all-repos"]);
        assert!(
            result.is_err(),
            "--all-repos requires --stale and should be rejected without it"
        );
    }

    // -- Status subcommand --

    #[test]
    fn status_parses() {
        let cli = parse(&["status"]);
        assert!(matches!(
            cli.command.unwrap(),
            Command::Status { json: false }
        ));
    }

    /// One row per `git paw status` invocation -> the parsed `json` flag.
    #[test]
    fn status_json_flag_parses() {
        for (args, expected_json) in [(vec!["status"], false), (vec!["status", "--json"], true)] {
            match parse(&args).command.unwrap() {
                Command::Status { json } => assert_eq!(json, expected_json, "args: {args:?}"),
                other => panic!("expected Status, got {other:?}"),
            }
        }
    }

    // -- List-CLIs subcommand --

    #[test]
    fn list_clis_parses() {
        let cli = parse(&["list-clis"]);
        assert!(matches!(
            cli.command.unwrap(),
            Command::ListClis { json: false }
        ));
    }

    #[test]
    fn list_clis_json_flag_parses() {
        let cli = parse(&["list-clis", "--json"]);
        assert!(matches!(
            cli.command.unwrap(),
            Command::ListClis { json: true }
        ));
    }

    // -- Add-CLI subcommand --

    #[test]
    fn add_cli_with_required_args() {
        let cli = parse(&["add-cli", "my-agent", "/usr/local/bin/my-agent"]);
        match cli.command.unwrap() {
            Command::AddCli {
                name,
                command,
                display_name,
            } => {
                assert_eq!(name, "my-agent");
                assert_eq!(command, "/usr/local/bin/my-agent");
                assert!(display_name.is_none());
            }
            other => panic!("expected AddCli, got {other:?}"),
        }
    }

    #[test]
    fn add_cli_with_display_name() {
        let cli = parse(&[
            "add-cli",
            "my-agent",
            "my-agent",
            "--display-name",
            "My Agent",
        ]);
        match cli.command.unwrap() {
            Command::AddCli {
                name,
                command,
                display_name,
            } => {
                assert_eq!(name, "my-agent");
                assert_eq!(command, "my-agent");
                assert_eq!(display_name.as_deref(), Some("My Agent"));
            }
            other => panic!("expected AddCli, got {other:?}"),
        }
    }

    // -- Remove-CLI subcommand --

    #[test]
    fn remove_cli_parses() {
        let cli = parse(&["remove-cli", "my-agent"]);
        match cli.command.unwrap() {
            Command::RemoveCli { name } => assert_eq!(name, "my-agent"),
            other => panic!("expected RemoveCli, got {other:?}"),
        }
    }

    // -- Help text quality --

    /// One row per subcommand: `<sub> --help` renders help (`DisplayHelp`) and
    /// surfaces every listed flag / copy-pasteable example anchor. Merges the
    /// per-flag `*_help_shows_*` and `*_help_lists_flags_and_examples` greps
    /// into a single table.
    #[test]
    fn subcommand_help_surfaces_expected_anchors() {
        let cases: &[(&[&str], &[&str])] = &[
            (
                &["start", "--help"],
                &["--specs-format", "--coordinated", "--bare", "--no-rebase"],
            ),
            (
                &["add", "--help"],
                &[
                    "--cli",
                    "--from-spec",
                    "git paw add feat/api --cli codex",
                    "--no-rebase",
                    "Skip rebasing the existing branch onto the default branch",
                ],
            ),
            (
                &["remove", "--help"],
                &[
                    "--keep-worktree",
                    "--force",
                    "git paw remove feat/wip --force",
                ],
            ),
            (&["stop", "--help"], &["pause", "purge"]),
            (
                &["approvals", "--help"],
                &["--session", "--limit", "--json", "git paw approvals --json"],
            ),
            (
                &["replay", "--help"],
                &[
                    "[AGENT]",
                    "--list",
                    "--session",
                    "--json",
                    "--raw",
                    "unmodified",
                    "git paw replay --json",
                ],
            ),
        ];
        for &(args, anchors) in cases {
            let mut full = vec!["git-paw"];
            full.extend_from_slice(args);
            let err = Cli::try_parse_from(full).expect_err("--help should display help");
            assert_eq!(
                err.kind(),
                clap::error::ErrorKind::DisplayHelp,
                "kind for {args:?}"
            );
            let help = err.to_string();
            for &anchor in anchors {
                assert!(
                    help.contains(anchor),
                    "{args:?} --help should surface {anchor:?}; got: {help}"
                );
            }
        }
    }

    /// Spec `supervisor-launch` — "Help text states unmerged branches are
    /// kept". `purge --help` must say branches with unmerged commits survive,
    /// and `--force` must not read as "delete them anyway".
    #[test]
    fn purge_help_states_unmerged_branches_are_kept() {
        let err = Cli::try_parse_from(["git-paw", "purge", "--help"])
            .expect_err("--help should display help");
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();
        let short = Cli::try_parse_from(["git-paw", "purge", "-h"])
            .expect_err("-h should display help")
            .to_string();
        assert!(
            short.contains("keeps branches with unmerged commits"),
            "the purge summary line should state branches are kept; got: {short}"
        );
        for anchor in [
            "fully merged",
            "is kept",
            "git worktree add '<path>' <branch>",
            "git branch -d <branch>",
            "Skip the confirmation prompt; never deletes a branch with unmerged commits",
            "lists every worktree with uncommitted changes",
            "--stale --force also purges stale sessions with uncommitted work",
        ] {
            assert!(
                help.contains(anchor),
                "purge --help should surface {anchor:?}; got: {help}"
            );
        }
        assert!(
            !help.contains("is a no-op"),
            "--stale --force is no longer a no-op pairing; got: {help}"
        );
        assert!(
            !help.contains("removes worktrees, branches, and state"),
            "purge --help must not claim it removes branches outright; got: {help}"
        );
    }

    /// The root `--help` lists every public subcommand plus the quick-start
    /// reference. Merges the individual `help_shows_*` / `root_help_lists_*`
    /// greps.
    #[test]
    fn root_help_lists_public_subcommands() {
        let err = Cli::try_parse_from(["git-paw", "--help"]).expect_err("--help displays help");
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();
        for anchor in [
            "add",
            "remove",
            "pause",
            "git paw pause",
            "replay",
            "approvals",
            "mcp",
            "attach",
            "completions",
        ] {
            assert!(
                help.contains(anchor),
                "root --help should surface {anchor:?}; got: {help}"
            );
        }
    }

    /// Hidden / internal subcommands never appear in root `--help`. Merges the
    /// `dashboard_does_not_appear_in_help` and `selftest_is_hidden_from_help`
    /// guards.
    #[test]
    fn root_help_hides_internal_subcommands() {
        let help = Cli::try_parse_from(["git-paw", "--help"])
            .unwrap_err()
            .to_string();
        for hidden in [
            "__dashboard",
            "__broker",
            "__broker-url",
            "__authority",
            "__record",
            "__prompt-profile",
            "__send",
            "__pane",
            "__capture-fixture",
            "selftest",
        ] {
            assert!(
                !help.contains(hidden),
                "root --help must not surface internal subcommand {hidden:?}; got: {help}"
            );
        }
        // `doctor` replaces `selftest` as the advertised diagnostic entry point.
        assert!(
            help.contains("doctor"),
            "root --help should surface doctor as the diagnostic entry point; got: {help}"
        );
    }

    /// A hidden subcommand is hidden from *discovery*, not disabled: parsing
    /// must still accept it so `git paw selftest` keeps working for dogfooding
    /// and CI.
    #[test]
    fn hidden_subcommands_remain_invocable() {
        for args in [
            vec!["selftest"],
            vec!["__dashboard"],
            vec![
                "__broker",
                "--session",
                "paw-x",
                "--log-path",
                "/tmp/x.broker.log",
            ],
            vec!["__prompt-profile", "--field", "approval_markers"],
            vec!["__prompt-profile", "--all"],
            vec!["__broker-url"],
            vec!["__authority"],
            vec!["__send", "--agent", "feat-x"],
            vec!["__pane", "--agent", "feat-x"],
            vec!["__pane", "--pane", "2"],
            vec![
                "__capture-fixture",
                "--agent",
                "feat-x",
                "--case",
                "bash-prompt",
                "--step",
                "approval",
                "--out",
                "tests/fixtures/clis/claude/1.0.0",
            ],
            vec![
                "__capture-fixture",
                "--agent",
                "feat-x",
                "--case",
                "banner",
                "--step",
                "detection",
                "--out",
                "/tmp/x",
                "--stdin",
                "--cli-version",
                "1.0.0",
            ],
        ] {
            assert!(
                Cli::try_parse_from(std::iter::once("git-paw").chain(args.iter().copied())).is_ok(),
                "hidden subcommand {args:?} should still parse"
            );
        }
    }

    /// Spec scenario "No classifier subcommand exists"
    /// (`approval-command-safety`, *git-paw makes no safety decision about an
    /// agent's command*): the retired `__classify` subcommand is GONE, not
    /// merely hidden. Parsing it must fail as an unrecognised subcommand, so a
    /// script that still calls it breaks loudly instead of silently getting a
    /// different behaviour.
    #[test]
    fn classify_subcommand_is_not_recognised() {
        let err = Cli::try_parse_from(["git-paw", "__classify"])
            .expect_err("__classify must no longer parse");
        assert_eq!(
            err.kind(),
            clap::error::ErrorKind::InvalidSubcommand,
            "__classify must fail as an unrecognised subcommand; got: {err}"
        );
    }

    #[test]
    fn version_flag_is_accepted() {
        let result = Cli::try_parse_from(["git-paw", "--version"]);
        // clap returns Err(DisplayVersion) for --version, which is expected
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayVersion);
    }

    #[test]
    fn help_flag_is_accepted() {
        let result = Cli::try_parse_from(["git-paw", "--help"]);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
    }

    // --- Gap #6: init_parses ---

    #[test]
    fn init_parses() {
        let cli = parse(&["init"]);
        assert!(matches!(cli.command.unwrap(), Command::Init));
    }

    // --- Gap #7: init_help_text ---

    #[test]
    fn init_help_text() {
        let result = Cli::try_parse_from(["git-paw", "init", "--help"]);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
    }

    /// `skill-package-deploy`: `git paw init --help` and `git paw start --help`
    /// name the installed package directory.
    #[test]
    fn init_and_start_help_name_the_installed_packages() {
        for sub in ["init", "start"] {
            let help = Cli::try_parse_from(["git-paw", sub, "--help"])
                .unwrap_err()
                .to_string();
            assert!(help.contains(".git-paw/skills/"), "{sub}: {help}");
        }
    }

    /// `orchestrator-skill-export`: `git paw init --help` names the exported
    /// orchestrator skill and the `AGENTS.md` pointer section.
    #[test]
    fn init_help_names_the_orchestrator_exports() {
        let err = Cli::try_parse_from(["git-paw", "init", "--help"]).unwrap_err();
        let help = err.to_string();
        assert!(
            help.contains(".git-paw/skills/orchestrator/SKILL.md"),
            "{help}"
        );
        assert!(help.contains("AGENTS.md"), "{help}");
    }

    #[test]
    fn unknown_subcommand_is_rejected() {
        let result = Cli::try_parse_from(["git-paw", "unknown-command"]);
        assert!(result.is_err());
    }

    #[test]
    fn add_cli_missing_required_args_is_rejected() {
        let result = Cli::try_parse_from(["git-paw", "add-cli"]);
        assert!(result.is_err());
    }

    // -- __dashboard subcommand --

    #[test]
    fn dashboard_parses() {
        let cli = parse(&["__dashboard"]);
        assert!(matches!(cli.command.unwrap(), Command::Dashboard));
    }

    // -- __broker subcommand --

    /// `cli-parsing` "__broker subcommand parses": the host takes the session
    /// name and its log path on argv.
    #[test]
    fn broker_parses_with_session_and_log_path() {
        let cli = parse(&[
            "__broker",
            "--session",
            "paw-demo",
            "--log-path",
            "/state/paw-demo.broker.log",
        ]);
        match cli.command.unwrap() {
            Command::Broker {
                session,
                log_path,
                port,
            } => {
                assert_eq!(port, None);
                assert_eq!(session, "paw-demo");
                assert_eq!(
                    log_path,
                    std::path::PathBuf::from("/state/paw-demo.broker.log")
                );
            }
            other => panic!("expected Command::Broker, got {other:?}"),
        }
    }

    // -- Approvals subcommand --

    #[test]
    fn approvals_parses_with_no_flags() {
        let cli = parse(&["approvals"]);
        match cli.command.unwrap() {
            Command::Approvals {
                session,
                limit,
                json,
            } => {
                assert!(session.is_none());
                assert!(limit.is_none());
                assert!(!json);
            }
            other => panic!("expected Approvals, got {other:?}"),
        }
    }

    #[test]
    fn approvals_with_session_limit_and_json() {
        let cli = parse(&[
            "approvals",
            "--session",
            "paw-other",
            "--limit",
            "5",
            "--json",
        ]);
        match cli.command.unwrap() {
            Command::Approvals {
                session,
                limit,
                json,
            } => {
                assert_eq!(session.as_deref(), Some("paw-other"));
                assert_eq!(limit, Some(5));
                assert!(json);
            }
            other => panic!("expected Approvals, got {other:?}"),
        }
    }

    #[test]
    fn approvals_rejects_non_numeric_limit() {
        let result = Cli::try_parse_from(["git-paw", "approvals", "--limit", "lots"]);
        assert!(result.is_err());
    }

    // -- Mcp subcommand --

    #[test]
    fn mcp_parses_with_no_flags() {
        let cli = parse(&["mcp"]);
        match cli.command.unwrap() {
            Command::Mcp { repo, log_file } => {
                assert!(repo.is_none());
                assert!(log_file.is_none());
            }
            other => panic!("expected Mcp, got {other:?}"),
        }
    }

    #[test]
    fn mcp_parses_with_repo() {
        let cli = parse(&["mcp", "--repo", "/path/to/repo"]);
        match cli.command.unwrap() {
            Command::Mcp { repo, .. } => {
                assert_eq!(repo.as_deref(), Some(std::path::Path::new("/path/to/repo")));
            }
            other => panic!("expected Mcp, got {other:?}"),
        }
    }

    #[test]
    fn mcp_parses_with_repo_and_log_file() {
        let cli = parse(&["mcp", "--repo", "/r", "--log-file", "/tmp/mcp.log"]);
        match cli.command.unwrap() {
            Command::Mcp { repo, log_file } => {
                assert_eq!(repo.as_deref(), Some(std::path::Path::new("/r")));
                assert_eq!(
                    log_file.as_deref(),
                    Some(std::path::Path::new("/tmp/mcp.log"))
                );
            }
            other => panic!("expected Mcp, got {other:?}"),
        }
    }

    #[test]
    fn mcp_rejects_daemon_and_http_flags() {
        // v0.7.0 ships stdio only — no --port / --host / --daemon / start / stop / status.
        for bad in [
            vec!["mcp", "--port", "9119"],
            vec!["mcp", "--host", "127.0.0.1"],
            vec!["mcp", "--daemon"],
            vec!["mcp", "start"],
            vec!["mcp", "stop"],
            vec!["mcp", "status"],
        ] {
            let mut full = vec!["git-paw"];
            full.extend(bad.iter().copied());
            assert!(
                Cli::try_parse_from(&full).is_err(),
                "mcp should reject {bad:?} in v0.7.0"
            );
        }
    }

    #[test]
    fn mcp_help_describes_supported_flags_and_config_snippet() {
        let result = Cli::try_parse_from(["git-paw", "mcp", "--help"]);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();
        assert!(
            help.contains("--repo"),
            "mcp --help should list --repo; got: {help}"
        );
        assert!(
            help.contains("--log-file"),
            "mcp --help should list --log-file; got: {help}"
        );
        assert!(
            help.contains("mcpServers"),
            "mcp --help should include a copy-pasteable Claude Desktop config snippet; got: {help}"
        );
        for forbidden in ["--port", "--host", "--daemon"] {
            assert!(
                !help.contains(forbidden),
                "mcp --help must not advertise {forbidden}; got: {help}"
            );
        }
    }

    // -- Config subcommand --

    #[test]
    fn config_check_parses_its_flag_matrix() {
        for (args, expected) in [
            (vec!["config", "check"], (false, false)),
            (vec!["config", "check", "--strict"], (true, false)),
            (vec!["config", "check", "--json"], (false, true)),
            (vec!["config", "check", "--strict", "--json"], (true, true)),
        ] {
            match parse(&args).command.unwrap() {
                Command::Config {
                    action: ConfigAction::Check { strict, json },
                } => assert_eq!((strict, json), expected, "args: {args:?}"),
                other => panic!("expected Config Check for {args:?}, got: {other:?}"),
            }
        }
    }

    #[test]
    fn config_migrate_parses_its_flags() {
        for (args, expected) in [
            (vec!["config", "migrate"], (false, None)),
            (vec!["config", "migrate", "--dry-run"], (true, None)),
            (
                vec!["config", "migrate", "--path", "/tmp/c.toml"],
                (false, Some(PathBuf::from("/tmp/c.toml"))),
            ),
            (
                vec!["config", "migrate", "--dry-run", "--path", "c.toml"],
                (true, Some(PathBuf::from("c.toml"))),
            ),
        ] {
            match parse(&args).command.unwrap() {
                Command::Config {
                    action: ConfigAction::Migrate { dry_run, path },
                } => assert_eq!((dry_run, path), expected, "args: {args:?}"),
                other => panic!("expected Config Migrate for {args:?}, got: {other:?}"),
            }
        }
    }

    #[test]
    fn config_migrate_help_names_the_default_file_and_the_path_flag() {
        let err = Cli::try_parse_from(["git-paw", "config", "migrate", "--help"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();
        for needle in [
            ".git-paw/config.toml",
            "--dry-run",
            "--path",
            "Examples:",
            "git paw config migrate --path ~/.config/git-paw/config.toml",
        ] {
            assert!(help.contains(needle), "missing {needle:?} in: {help}");
        }
    }

    #[test]
    fn config_without_an_action_is_refused() {
        assert!(Cli::try_parse_from(["git-paw", "config"]).is_err());
    }

    #[test]
    fn config_check_help_contrasts_validating_files_with_doctor() {
        let err = Cli::try_parse_from(["git-paw", "config", "check", "--help"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();
        for needle in [
            "validates the configuration files",
            "git paw doctor",
            "diagnoses the environment",
            "--strict",
            "--json",
            "Examples:",
            "~/.config/git-paw/config.toml on Linux",
            "~/Library/Application Support/git-paw/config.toml on macOS",
        ] {
            assert!(help.contains(needle), "missing {needle:?} in: {help}");
        }
    }

    // -- Doctor subcommand --

    #[test]
    fn doctor_parses_its_flag_matrix() {
        for (args, expected) in [
            (vec!["doctor"], (false, false, false)),
            (vec!["doctor", "--json"], (true, false, false)),
            (vec!["doctor", "--live"], (false, true, false)),
            (vec!["doctor", "--json", "--live"], (true, true, false)),
            (vec!["doctor", "--fix"], (false, false, true)),
            (vec!["doctor", "--fix", "--json"], (true, false, true)),
        ] {
            match parse(&args).command.unwrap() {
                Command::Doctor {
                    json, live, fix, ..
                } => {
                    assert_eq!((json, live, fix), expected, "args: {args:?}");
                }
                other => panic!("expected Doctor for {args:?}, got: {other:?}"),
            }
        }
    }

    #[test]
    fn doctor_help_describes_the_groups_and_the_records_only_fix() {
        let result = Cli::try_parse_from(["git-paw", "doctor", "--help"]);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();

        for group in [
            "Environment",
            "Config",
            "Broker",
            "Coordination",
            "Session",
            "Hygiene",
        ] {
            assert!(
                help.contains(group),
                "doctor --help should name the '{group}' group; got: {help}"
            );
        }
        for flag in ["--json", "--live", "--fix", "git paw doctor --fix"] {
            assert!(
                help.contains(flag),
                "doctor --help should list {flag}; got: {help}"
            );
        }
        assert!(
            help.contains("git paw doctor"),
            "doctor --help should include a usage example; got: {help}"
        );
        for bound in ["never deletes", "worktrees or branches", "processes"] {
            assert!(
                help.contains(bound),
                "doctor --help should state the --fix safety bound '{bound}'; got: {help}"
            );
        }
        assert!(
            !help.contains("--repair"),
            "doctor offers --fix, not --repair; got: {help}"
        );
    }

    #[test]
    fn doctor_rejects_unknown_flags() {
        for flag in ["--repair", "--smoke", "--anything"] {
            assert!(
                Cli::try_parse_from(["git-paw", "doctor", flag]).is_err(),
                "doctor should reject {flag}"
            );
        }
    }

    // -- Completions subcommand --

    #[test]
    fn completions_parses_supported_shells() {
        for (arg, expected) in [
            ("bash", clap_complete::Shell::Bash),
            ("zsh", clap_complete::Shell::Zsh),
            ("fish", clap_complete::Shell::Fish),
        ] {
            match parse(&["completions", arg]).command.unwrap() {
                Command::Completions { shell } => {
                    assert_eq!(shell, expected, "arg: {arg:?}");
                }
                other => panic!("expected Completions for {arg:?}, got: {other:?}"),
            }
        }
    }

    #[test]
    fn completions_rejects_unsupported_shell() {
        let result = Cli::try_parse_from(["git-paw", "completions", "not-a-shell"]);
        assert!(
            result.is_err(),
            "completions should reject an unknown shell"
        );
    }

    #[test]
    fn completions_requires_a_shell_argument() {
        let result = Cli::try_parse_from(["git-paw", "completions"]);
        assert!(result.is_err(), "completions requires a shell argument");
    }

    // -- No `resume` subcommand --

    #[test]
    fn resume_is_rejected_as_unknown_subcommand() {
        let result = Cli::try_parse_from(["git-paw", "resume"]);
        assert!(result.is_err(), "resume must not be a valid subcommand");
        assert_eq!(
            result.unwrap_err().kind(),
            clap::error::ErrorKind::InvalidSubcommand
        );
    }

    // -- Selftest subcommand --

    #[test]
    fn selftest_parses_with_no_args() {
        let cli = parse(&["selftest"]);
        assert!(matches!(cli.command.unwrap(), Command::Selftest));
    }

    #[test]
    fn selftest_rejects_unknown_flags() {
        let result = Cli::try_parse_from(["git-paw", "selftest", "--anything"]);
        assert!(result.is_err(), "selftest takes no flags");
    }

    #[test]
    fn selftest_help_describes_isolated_lifecycle_with_example() {
        let result = Cli::try_parse_from(["git-paw", "selftest", "--help"]);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = err.to_string();
        assert!(
            help.contains("dummy CLI"),
            "selftest --help should describe the dummy CLI; got: {help}"
        );
        assert!(
            help.to_lowercase().contains("no real ai cli")
                || help.to_lowercase().contains("no llm")
                || help.to_lowercase().contains("real ai cli backend"),
            "selftest --help should say no real LLM backend is required; got: {help}"
        );
        assert!(
            help.contains("git paw selftest"),
            "selftest --help should include a usage example; got: {help}"
        );
        // Reframed as doctor's live arm: the help must say it is internal and
        // point at the command that now owns the diagnostic surface.
        let lowered = help.to_lowercase();
        assert!(
            lowered.contains("internal diagnostic"),
            "selftest --help should mark it an internal diagnostic; got: {help}"
        );
        assert!(
            lowered.contains("doctor"),
            "selftest --help should name doctor as the surface it is the live arm of; \
             got: {help}"
        );
    }

    /// Scenario "start parses --profile" (`cli-parsing`).
    #[test]
    fn start_parses_profile() {
        match parse(&["start", "--profile", "routine", "--branches", "feat/a"])
            .command
            .unwrap()
        {
            Command::Start {
                profile, branches, ..
            } => {
                assert_eq!(profile.as_deref(), Some("routine"));
                assert_eq!(branches, Some(vec!["feat/a".to_string()]));
            }
            other => panic!("expected Start, got {other:?}"),
        }
    }

    /// Scenario "add parses --profile" (`cli-parsing`).
    #[test]
    fn add_parses_profile() {
        match parse(&["add", "feat/a", "--profile", "routine"])
            .command
            .unwrap()
        {
            Command::Add { profile, .. } => assert_eq!(profile.as_deref(), Some("routine")),
            other => panic!("expected Add, got {other:?}"),
        }
    }

    /// Scenarios "--profile conflicts with --cli and --preset" and
    /// "--profile and --cli conflict".
    #[test]
    fn profile_conflicts_with_cli_and_preset() {
        for (args, other) in [
            (
                &[
                    "git-paw",
                    "start",
                    "--profile",
                    "routine",
                    "--cli",
                    "claude",
                ][..],
                "--cli",
            ),
            (
                &[
                    "git-paw",
                    "start",
                    "--profile",
                    "routine",
                    "--preset",
                    "dev",
                ][..],
                "--preset",
            ),
            (
                &[
                    "git-paw",
                    "add",
                    "feat/a",
                    "--profile",
                    "routine",
                    "--cli",
                    "claude",
                ][..],
                "--cli",
            ),
        ] {
            let msg = Cli::try_parse_from(args)
                .expect_err("conflicting flags must be rejected")
                .to_string();
            assert!(
                msg.contains("--profile") && msg.contains(other),
                "{args:?}: the error should name both flags; got: {msg}"
            );
        }
    }

    /// `--profile` is documented with a `long_about` example on both
    /// subcommands.
    #[test]
    fn profile_has_help_and_examples_on_start_and_add() {
        for sub in ["start", "add"] {
            let help = Cli::try_parse_from(["git-paw", sub, "--help"])
                .expect_err("--help exits")
                .to_string();
            assert!(help.contains("--profile <NAME>"), "{sub}: {help}");
            assert!(help.contains("--profile routine"), "{sub} example: {help}");
        }
    }

    /// Scenario "delegate parses a name and a task".
    #[test]
    fn delegate_parses_a_name_and_a_task() {
        match parse(&["delegate", "explorer", "--task", "map the config loader"])
            .command
            .unwrap()
        {
            Command::Delegate { name, task, list } => {
                assert_eq!(name.as_deref(), Some("explorer"));
                assert_eq!(task.as_deref(), Some("map the config loader"));
                assert!(!list);
            }
            other => panic!("expected Delegate, got {other:?}"),
        }
    }

    /// Scenario "delegate --list needs no name".
    #[test]
    fn delegate_list_needs_no_name() {
        match parse(&["delegate", "--list"]).command.unwrap() {
            Command::Delegate { name, list, .. } => {
                assert!(list);
                assert!(name.is_none());
            }
            other => panic!("expected Delegate, got {other:?}"),
        }
        assert!(Cli::try_parse_from(["git-paw", "delegate", "--list", "explorer"]).is_err());
        assert!(Cli::try_parse_from(["git-paw", "delegate", "--list", "--task", "x"]).is_err());
    }

    /// Scenario "delegate without a name or --list is rejected".
    #[test]
    fn delegate_without_a_name_or_list_is_rejected() {
        let msg = Cli::try_parse_from(["git-paw", "delegate"])
            .expect_err("a name or --list is required")
            .to_string();
        assert!(msg.contains("NAME") && msg.contains("--list"), "{msg}");
    }

    /// Scenario "delegate appears in help".
    #[test]
    fn delegate_appears_in_help() {
        let help = Cli::try_parse_from(["git-paw", "--help"])
            .expect_err("--help exits")
            .to_string();
        assert!(help.contains("delegate"), "{help}");
        let sub = Cli::try_parse_from(["git-paw", "delegate", "--help"])
            .expect_err("--help exits")
            .to_string();
        assert!(sub.contains("git paw delegate --list"), "{sub}");
    }

    /// Scenario "Zero is rejected": `--max-agents 0` is a usage error naming
    /// the flag.
    #[test]
    fn a_zero_max_agents_flag_is_a_usage_error() {
        let err = Cli::try_parse_from(["git-paw", "start", "--branches", "a", "--max-agents", "0"])
            .expect_err("zero agents is refused");
        assert_eq!(err.exit_code(), 2);
        assert!(err.to_string().contains("--max-agents"), "{err}");
    }

    /// `finish` refuses both policy flags together, and `--verified` with
    /// branch names, as usage errors (exit 2).
    #[test]
    fn conflicting_finish_flags_are_usage_errors() {
        for (args, named) in [
            (
                &["git-paw", "finish", "feat/x", "--merge-commit", "--ff-only"][..],
                "--ff-only",
            ),
            (
                &["git-paw", "finish", "--verified", "feat/a"][..],
                "--verified",
            ),
        ] {
            let err = Cli::try_parse_from(args).expect_err("conflicting flags are refused");
            assert_eq!(err.exit_code(), 2, "{args:?}");
            assert!(err.to_string().contains(named), "{args:?}: {err}");
        }
    }
}
