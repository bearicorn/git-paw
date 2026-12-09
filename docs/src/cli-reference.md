# CLI Reference

git-paw is invoked as `git paw` (or `git-paw`). Below is the reference for all subcommands and flags.

## `git paw`

Running with no subcommand is equivalent to `git paw start`.

```
Parallel AI Worktrees — orchestrate multiple AI coding CLI sessions across git worktrees

Usage: git-paw [COMMAND]

Commands:
  start        Launch a new session or reattach to an existing one
  add          Attach a new worktree + agent pane to a running session
  remove       Detach a single agent from a running session
  finish       Integrate branches into a target branch in order, then tear their agents down
  pause        Pause the session (detaches client, stops broker, leaves CLIs running)
  stop         Stop the session (kills tmux, keeps worktrees and state)
  purge        Remove all worktrees and session state; keeps branches with unmerged commits
  forget       Drop a stopped session's record once it lists no agents; deletes no worktree or branch
  status       Show session state for the current repo
  attach       Reattach the current terminal to the running session for this repo
  list-clis    List detected and custom AI CLIs
  add-cli      Register a custom AI CLI
  remove-cli   Unregister a custom AI CLI
  setup-cli    Apply git-paw's setup items to one AI CLI's own settings
  init         Initialize .git-paw/ directory and configuration
  delegate     Run a delegate profile once, headless, at the repository root
  replay       Show what each agent did in a session, and when
  approvals    Report the permission prompts a session escalated for a human decision
  mcp          Run a Model Context Protocol (MCP) server over stdio
  doctor       Diagnose the environment, configuration, and repository state
  config       Validate git-paw's configuration files
  completions  Print a shell completion script to stdout
  help         Print this message or the help of the given subcommand(s)

Options:
  -h, --help     Print help (see more with '--help')
  -V, --version  Print version

Quick Start:

  # Launch interactive session (picks CLI and branches)
  git paw

  # Use Claude on specific branches
  git paw start --cli claude --branches feat/auth,feat/api

  # Check session status
  git paw status

  # Diagnose the environment before launching
  git paw doctor

  # Pause session (detaches client, stops broker, keeps CLIs alive)
  git paw pause

  # Stop session (kills CLIs, preserves worktrees for later)
  git paw stop

  # Remove everything
  git paw purge
```

## `git paw init`

Initializes a repository for git-paw. Creates the `.git-paw/` directory, a default `config.toml`, the logs directory, the bundled helpers and the exported orchestrator skills, adds the orchestrator pointer to `AGENTS.md`, and sets up `.gitignore`.

```
Usage: git-paw init

Options:
  -h, --help  Print help
```

Running `init` is idempotent — it's safe to run multiple times.

When it writes a fresh `config.toml`, init asks which spec system the project
uses (recorded in `[specs]`; git-paw never auto-detects it) and "Use
coordinated mode by default?", writing `default_mode` (and, on yes, the test
command as `[orchestrator.gates] test_command`). A non-interactive run writes a
commented `[specs]` template and `default_mode = "bare"` instead. Init never
stamps `version = 2` onto a file that still has a version-1 `[supervisor]`
table; it prints one line pointing at [`git paw config migrate`](#git-paw-config-migrate)
instead, which rewrites the file in the version-2 layout. Re-running init
on an existing config is the upgrade path after a version bump — see
[Upgrading an Existing Config](configuration/README.md#upgrading-an-existing-config).

**What it creates:**
- `.git-paw/config.toml` — default configuration
- `.git-paw/logs/` — log directory (added to `.gitignore`)
- `.git-paw/tmp/` — repo-local scratch for isolated verify worktrees and
  self-test sessions (added to `.gitignore`; preferred over OS temp because
  it is OS-independent)
- `.git-paw/skills/orchestrator/scripts/sweep.sh` — bundled orchestrator helper
- `.git-paw/skills/coordination/scripts/broker.sh` — bundled agent-broker helper (the agent side
  of `sweep.sh`); the agent boot block calls it to self-report to the broker.
  See [Coordination → Broker helper](user-guide/coordination.md#broker-helper)
- `.git-paw/skills/docs-fetch/scripts/docs-fetch.sh` — bundled agent helper that fetches
  documentation on demand (see [Docs Fetch Skill](user-guide/docs-fetch.md))
- `.git-paw/skills/<package>/scripts/_paw_common.sh` — shared preamble the
  bundled helpers source (installed beside each helper) for repository-root
  and main-checkout resolution, Python 3 detection, and broker /
  docs URL discovery. Binary-managed like the helpers themselves: it is
  overwritten on every `git paw init` and every `git paw start`, and a
  helper cannot run without it. Every broker call the helpers make gives up
  after 2 seconds to connect and 10 seconds in total (the `events` long-poll
  waits longer), so a broker that never answers fails the call instead of
  hanging it. `GIT_PAW_BROKER_URL`, when set to a loopback `http://host:port`,
  takes precedence over the `[broker]` address in `.git-paw/config.toml`; any
  other value is ignored with a warning. Every session sets it for its panes,
  and the unattended drive loop sets it to the session's recorded broker
- `.git-paw/skills/orchestrator/SKILL.md` — the orchestrator skill, rendered
  with your `[orchestrator.gates]` commands and configured spec format, for the
  agent you drive the session with; `.git-paw/skills/cli-setup/SKILL.md` beside
  it. Every `git paw start` re-renders them from the current config. See
  [Quick Start: Orchestrator Mode](quick-start-orchestrator.md)
- an orchestrator pointer section in the root `AGENTS.md`, between
  `<!-- git-paw-orchestrator:start -->` and `<!-- git-paw-orchestrator:end -->`
  (the file is created when absent; see [AGENTS.md](user-guide/agents-md.md))
- every bundled skill package under `.git-paw/skills/<package>/` — its
  rendered `SKILL.md`, its helpers under `scripts/` (executable) and any
  `references/` — with each helper also copied byte-identical to the
  deprecated compatibility path `.git-paw/scripts/<helper>`. See
  [Skill Templates → Installed packages](user-guide/skill-templates.md#installed-packages)
- `.gitignore` entries for every runtime path under `.git-paw/` except
  `config.toml`: `.git-paw/logs/`, `.git-paw/tmp/`, `.git-paw/worktrees/`
  (where agent worktrees live under the default `child` placement),
  `.git-paw/skills/`, `.git-paw/scripts/`, `.git-paw/sessions/`,
  `.git-paw/session-summary.md`, `.git-paw/session-learnings.md`,
  `.git-paw/AGENTS.local.md`, `.git-paw/.sweep-progress`,
  `.git-paw/.sweep-stuck-dedup` and `.git-paw/.add-remove.lock` — so
  `git add .git-paw/` stages only the config

A re-run reports a binary-managed file (a helper, an exported skill, the
pointer section) as `Updated` only when its content changed, and closes with
`Already initialized. Nothing to do.` only when nothing was created or changed.

Init also writes a self-ignoring `.git-paw/scripts/.gitignore` (`*`), so the
compatibility copies stay out of `git add -A` even where `.gitignore` predates
the entry. When files under those ignored paths are still tracked in the index,
init prints the `git rm -r --cached <paths>` command to untrack them; it never
changes the index itself, and the report is not counted as a change. When an
existing `.git-paw/config.toml` fails to load, init still creates missing
directories and reconciles `.gitignore`, but renders nothing from defaults and
exits non-zero naming the file and the error. See
[Upgrading git-paw](user-guide/doctor.md#upgrading-git-paw).

**Example:**
```bash
git paw init
```

## `git paw start`

Smart start: reattaches if a session is active, recovers if stopped/crashed, or launches a new interactive session. Reattach is checked before anything else — including entering coordinated mode — so re-running `start` against a repository that already has a live session never forks a second, parallel one; see [Reattaching instead of forking](user-guide/session-lifecycle.md#reattaching-instead-of-forking).

On an existing session, `start` prints a resume summary before it attaches (or before the `Attach with:` hint when it is not run from a terminal): one line per agent with its branch, its CLI, how it comes back (`resumes session <id>`, `starts fresh` or `running`), its uncommitted file count, its commits ahead of the default branch, and its files changed / insertions / deletions against the merge base. A missing worktree is flagged with a pointer to `git paw doctor`. A fresh launch prints no summary. See [The resume summary](user-guide/session-lifecycle.md#the-resume-summary).

Before any agent pane is launched, every `start` — bare, spec-driven or
coordinated — installs the bundled skill packages at the repository root
exactly as `git paw init` does, writing only files that are missing or differ
from a fresh render of the current config. A fresh clone therefore gets its
root helpers without `git paw init`, and an `[orchestrator.gates]` command added
after `init` reaches `.git-paw/skills/orchestrator/SKILL.md` on the next start.
It never writes the config, `.gitignore` or `AGENTS.md`. Each agent worktree
receives the packages selected for it — `coordination` when the broker is
enabled, `docs-fetch` when `docs_base_url` is set — under its own
`.git-paw/skills/`, and the same packages' skills are injected into its
managed block.

When generated files under `.git-paw/` are tracked in the index, each `start`
that launches or recovers a session prints one warning on stderr naming them
and the `git rm -r --cached <paths>` command; it does not change the launch or
its exit code. See [Upgrading git-paw](user-guide/doctor.md#upgrading-git-paw).

A session left with **no agents** never silently drops a launch selection
(`--branches`, `--specs`, `--from-all-specs`): a stopped one is replaced by a fresh
session running the selection, and a running one is refused with a pointer to
`git paw add`. A session that still has agents is revived as before, with a
one-line notice that the selection was not applied. See [Refilling an emptied session](user-guide/session-lifecycle.md#refilling-an-emptied-session).

A **stale** session — its receipt says active but its tmux session is gone,
for example after the tmux server crashed — is recovered like a stopped one:
its panes are rebuilt on the recorded worktrees and each agent is relaunched.
No worktree, branch or receipt is removed, so uncommitted work survives. Before
recovering, `start` prints:

```
notice: session 'paw-x' was active but its tmux session no longer exists (last seen <time>);
        recovering it on its existing worktrees
```

A launch selection given with the command is not applied to the recovered
session. Under `--unattended` the recovered session is then driven, and any
drive-loop binding the dead session left behind is superseded. To discard a
stale session instead, run `git paw purge` (prompted) or `git paw purge --stale`.

```
Usage: git-paw start [OPTIONS]

Options:
      --cli <CLI>                    AI CLI to use (skips CLI picker)
      --profile <NAME>               Worker profile from [profiles.<name>] for every branch (skips CLI picker)
      --branches <BRANCHES>          Comma-separated branches (skips branch picker)
      --from-all-specs               Launch from every discovered spec across all configured formats
      --specs [<SPECS>...]           Comma-separated spec names; bare flag opens picker (TTY required)
      --specs-format <SPECS_FORMAT>  Override spec format (openspec, markdown, speckit, superpowers) [possible values: openspec, markdown, speckit, superpowers]
      --dry-run                      Preview the session plan without executing; each worker's `runs:` line is its exact pane command
      --preset <PRESET>              Use a named preset from config
      --coordinated                  Start in coordinated mode: one coding agent per pane; orchestrate from your own session via .git-paw/AGENTS.local.md
      --bare                         Start in bare mode (worktrees and agent panes only), overriding default_mode in config
      --dashboard                    Open the usage-and-events dashboard at pane 0 for this launch (needs the broker)
      --force                        Launch even when selected specs have uncommitted changes
      --no-rebase                    Skip rebasing existing agent branches onto the default branch before opening worktrees
      --max-agents <N>               Most coding agents this session may hold; overrides [layout] max_agents (default 25)
      --unattended                   Drive the coordinated wave to completion unattended: escalate every permission prompt for a human decision without blocking the wave, detect completion, exit with a summary (approves nothing). On a repo with a live coordinated session, binds a new drive loop to it instead of launching. With `[drive] budget_max_tokens` / `budget_max_cost` set, the loop stops starting work on a breach; `budget_on_exhausted = "abandon"` ends the run non-zero.
  -h, --help                         Print help (see more with '--help')
```

| Flag | Accepted values | Purpose |
|------|-----------------|---------|
| `--cli` | name of a detected or custom CLI | Skip the interactive CLI picker; assign this CLI to every agent that doesn't otherwise pin one. |
| `--profile` | name of a worker profile (`[profiles.<name>]`, `kind = "worker"`) | Skip the interactive CLI picker; launch every branch with this [agent profile](user-guide/agent-profiles.md) — its CLI, `args`, approval level and role skill. Conflicts with `--cli` and `--preset`. A name that is no profile, or a delegate profile, fails the launch. |
| `--branches` | comma-separated branches | Skip the interactive branch picker; launch one worktree per branch. |
| `--from-all-specs` | (flag) | Launch every discovered spec across the configured backend. Mutually exclusive with `--specs`. |
| `--specs` | comma-separated spec names; bare flag opens a multi-select picker (TTY required) | Narrow the session to named specs or open the picker. Mutually exclusive with `--from-all-specs`. |
| `--specs-format` | `openspec`, `markdown`, `speckit`, `superpowers` | Select the spec system for this launch (overrides `[specs] type` in config). git-paw does not auto-detect the spec system from the filesystem. |
| `--dry-run` | (flag) | Print the session plan; create no worktrees and run no tmux commands. Each worker's `runs:` line is the exact pane command (`command`, `args`, approval flags), and an ambiguous PATH shim fails the dry run as it would the launch. |
| `--preset` | preset name from config | Use a named `[presets.<name>]` entry. |
| `--coordinated` | (flag) | Start in coordinated mode: the broker and one coding agent per pane (from pane 1 when the session has a [dashboard](user-guide/dashboard.md) at pane 0, from pane 0 otherwise); you orchestrate from your own agent session via `.git-paw/AGENTS.local.md`. Overrides `default_mode = "bare"`. Mutually exclusive with `--bare`. Deprecated spelling: `--supervisor` (hidden; warns; removed in 1.0.0). |
| `--bare` | (flag) | Start in bare mode — worktrees and agent panes only (highest precedence in the [resolution chain](#start-mode-resolution-chain)). Overrides `default_mode = "coordinated"`. Mutually exclusive with `--coordinated` and `--unattended`. Deprecated spelling: `--no-supervisor` (hidden; warns; removed in 1.0.0). |
| `--dashboard` | (flag) | Open the [usage-and-events dashboard](user-guide/dashboard.md) at pane 0 for this launch, whatever [`[dashboard] enabled`](configuration/README.md#dashboard) says; the agents then start at pane 1. The dashboard needs the broker: on a launch that runs no broker (bare mode without `[broker] enabled = true`), `--dashboard` fails before any worktree is created, with an error naming `[broker] enabled` and coordinated mode. Combines with `--coordinated`, `--bare`, `--unattended` and every selection flag. A session keeps the dashboard it was started with; restart from pause and recovery ignore the flag. |
| `--force` | (flag) | Launch from specs even when a selected spec has uncommitted changes: `git paw start --from-all-specs --force`. Without it, a spec-mode launch, in coordinated mode as well as bare mode, whose specs are untracked or modified exits **2** before creating any worktree, session or tmux server, naming each spec and `start --force`: worktree agents check out committed history, so they would not see the changes. Each spec is checked where its format keeps it (an `OpenSpec` change directory, a Spec Kit feature directory, a Markdown file). With `--force` the launch proceeds and prints one warning naming the specs it ignored. A `--dry-run` preview never refuses: it warns and shows the plan. A spec kept outside the repository (`[specs] dir = "../shared-specs"`) is not checked. |
| `--no-rebase` | (flag) | Skip the default-on rebase of existing agent branches onto the repository's default branch. The rebase always runs inside the branch's own worktree, never in the main checkout: a branch with no worktree gets its worktree first and is rebased there. Without `--no-rebase`, a branch is still never rebased over uncommitted work: when its worktree has changes besides git-paw's own `.git-paw/` files, or its status cannot be read, `start` launches the branch on its current HEAD, leaves the changes untouched and prints one stderr notice, `notice: rebase skipped for '<branch>': <reason>. Pass --no-rebase to launch without a rebase.` With `--no-rebase` there is no check and no notice. |
| `--max-agents` | integer ≥ 1 | Cap on coding agents for this launch, overriding [`[layout] max_agents`](configuration/README.md#layout) (default 25). A launch above the cap is refused before anything is created. The cap is recorded with the session, so `git paw add` keeps refusing past it whatever the config says later. `0` is a usage error. |
| `--unattended` | (flag) | Run the coordinated wave to completion with no human in the seat: engages coordinated mode and drives an in-process loop that escalates every live permission prompt for a human decision without blocking the wave, detects completion, and exits with a summary. It approves nothing. On a repository that already has a live coordinated session, binds a new drive loop to it instead of launching. With `[drive] budget_max_tokens` / `budget_max_cost` set, the loop stops starting work on a breach; `budget_on_exhausted = "abandon"` ends the run with exit 1 and `error: Budget: the unattended run ended on a budget cap (budget-exhausted); the agents are still running`. Mutually exclusive with `--bare`. |

`--supervisor` and `--no-supervisor` still parse until 1.0.0 as hidden aliases
of `--coordinated` and `--bare`: each produces exactly the same launch, is
subject to the same conflict rules, and prints one deprecation warning on
stderr naming its replacement. Neither appears in `--help` or in the shell
completion scripts.

`--from-all-specs` and `--specs` are mutually exclusive — one launches every
discovered spec, the other narrows to a subset or opens the picker.

`--unattended` engages coordinated mode (equivalent to also passing
`--coordinated`) and then drives the wave to completion in-process instead of
returning with an attach hint: it polls the panes on a ~15-second cadence,
escalates **every** live permission prompt it finds — on any coding pane — for a human decision WITHOUT blocking the rest of the wave,
and exits with a summary on completion, a stuck signal, a budget cap under
`abandon`, the session being torn down, or `SIGINT`/`SIGTERM`/`SIGHUP`
(outcome `interrupted`, exit status 1). After ~25 minutes without progress (no
new commit on a coding branch and no agent phase advance) it publishes a
`[drive] heartbeat:` notice to the orchestrator on the broker and keeps
running; every exit is announced with a `[drive] loop exited: <outcome>`
notice before the summary prints. A script that relied on the loop returning
after an idle interval must stop it with `SIGTERM`. It is designed for detached operation and needs no attached
terminal. It is mutually exclusive with `--bare`.

**It approves nothing.** git-paw sends no approval keystroke on its own
initiative; whether a command runs without a prompt is decided by the agent
CLI's own permission system. For a run that truly does not stop, pre-approve
the commands in that CLI's own allow rules, or use
`[workers] approval = "full-auto"` inside the documented sandbox. See
[Coordinated mode → Unattended mode](user-guide/supervisor.md#unattended-mode---unattended).

**On a repository that already has a live coordinated session**, `--unattended`
binds a *new* drive loop to that session instead of launching or refusing: an
active session is driven as it stands (no pane rebuilt, no worktree touched,
nothing injected), a paused one is revived first, a stopped one recovered
first. The terminal is never attached. Launch-selection flags are not applied
to a live session (a one-line notice says so), so re-running the command that launched a wave is what
drives it again after its loop exits. The loop drives the session's own roster
and reaches the broker at the endpoint recorded for that session, not the
configured one. A session launched in bare mode is refused — it
leaves its prompts for a human to submit. At most one drive loop may drive a
session at a time; a second `--unattended` refuses, naming the holding process,
before changing anything. See
[Re-attaching a drive loop to a live session](user-guide/supervisor.md#re-attaching-a-drive-loop-to-a-live-session).

No orchestrator runs inside the session — it drives from your own agent
session, pointed at `.git-paw/AGENTS.local.md` — so the loop sweeps and types
into **coding-agent panes only** and records every judgment call (a live
prompt, a worker's question, a merge decision, a non-converging branch) as a
broker review item, injecting nothing into any pane. The loop never waits on a
reply. Nudges aimed at a *worker* pane stop once that worker has finished
(`done`/`verified`) — but not while it is merely quiet at
`blocked`/`committed`, where the correction loop must still reach it. See
[the loop is a pump, the orchestrator is the brain](user-guide/supervisor.md#the-loop-is-a-pump-the-orchestrator-is-the-brain).

The selection flags compose with `--coordinated`: `git paw start --coordinated
--specs a,b` launches a coordinated session for **only** the named subset (`a`
and `b`), exactly matching the bare `--specs` behaviour. `--coordinated
--from-all-specs` launches every discovered spec, and `--coordinated --specs`
with no value opens the multi-select picker.

**Examples:**
```bash
git paw start
git paw start --cli claude
git paw start --cli claude --branches feat/auth,feat/api
git paw start --profile routine --branches feat/auth   # worker profile from [profiles.routine]
git paw start --dry-run
git paw start --preset backend

# Launch every discovered spec
git paw start --from-all-specs
git paw start --from-all-specs --cli claude
git paw start --from-all-specs --dry-run

# Narrow to specific specs or open the multi-select picker
git paw start --specs add-auth,fix-session
git paw start --specs   # interactive picker (requires a TTY)

# Coordinated mode honours the same selection flags
git paw start --coordinated --specs add-auth        # one agent, for add-auth only
git paw start --coordinated --from-all-specs        # one agent per discovered spec

# Add the usage-and-events dashboard at pane 0 for this launch
git paw start --coordinated --dashboard

# Start bare for this session even when `default_mode = "coordinated"` is set
git paw start --bare
git paw start --from-all-specs --bare

# Run the whole wave to completion with no human in the seat (detached)
git paw start --unattended --from-all-specs
git paw start --unattended --branches feat/auth,feat/api

# After the loop exits (stuck, interrupted): the same command again
# binds a new loop to the still-live session
git paw start --unattended --from-all-specs
```

Every launch path refuses, before creating any worktree or pane, a session whose branches do not all derive distinct broker `agent_id`s. The id is the slugified branch name, so two different branches can map to one: `git paw start --branches feat/x,feat-x` fails naming both branches and the shared id `feat-x`, because the two agents would otherwise share an inbox and receive each other's feedback and verdicts. Rename one branch so the ids differ. (Only when the broker is enabled; with it off, nothing addresses agents by id and the launch proceeds as before.)

### Start-mode resolution chain

git-paw decides whether a session runs in coordinated or bare mode using this order (first match wins):

1. `--bare` (or its deprecated spelling `--no-supervisor`) → bare (no prompt, regardless of config).
2. `--coordinated` (or its deprecated spelling `--supervisor`) or `--unattended` → coordinated (no prompt).
3. `default_mode = "coordinated"` in the merged config → coordinated (no prompt).
4. `default_mode = "bare"` in the merged config → bare (no prompt).
5. No `default_mode` + `--dry-run` → bare (skip prompt).
6. No `default_mode` + interactive TTY → prompt "Start in coordinated mode?".
7. No `default_mode` + non-TTY → bare (fallback).

`default_mode` is read after migration, so a version-1 `[supervisor] enabled =
true` resolves as coordinated and `enabled = false` (or a `[supervisor]` table
without `enabled`) as bare — see
[`default_mode`](configuration/README.md#default_mode).

`--coordinated` and `--bare` are mutually exclusive at parse time, under any spelling of either; passing both is rejected by clap before any command runs. So are `--unattended` and `--bare`.

See [Spec-Driven Launch](user-guide/spec-driven-launch.md) for details on spec formats and configuration.

## `git paw add`

Hot-attaches a worktree and agent pane to a running session — bare, spec-driven or coordinated — without a stop/purge/restart. The agent grid re-tiles to the layout a `start` of that many agents would produce, the new branch is registered in the session, and the agent boots with the same broker boot block + initial prompt a start-time agent receives. The orchestrator discovers it passively on its next broker poll, and an in-process drive loop picks it up on its next sweep — no restart.

Provide a branch name, or use `--from-spec` to derive the branch (and CLI) from a spec discovered in the configured spec system — OpenSpec, Markdown, Spec Kit, or Superpowers (same resolution as `start --specs NAME`). Adding past the session's agent cap — the one recorded at launch from `--max-agents` or [`[layout] max_agents`](configuration/README.md#layout), 25 by default — is rejected with the same cap message `start` uses. The re-tile uses the column count the session was launched with, not the current config. Adding to a paused session leaves the new pane paused until `git paw start`.

```
Usage: git-paw add [OPTIONS] [BRANCH]

Arguments:
  [BRANCH]  Branch to attach (omit when using --from-spec)

Options:
      --cli <CLI>              AI CLI for the new pane (defaults to the session's default CLI)
      --profile <NAME>         Worker profile from [profiles.<name>] for the new pane
      --from-spec <FROM_SPEC>  Derive branch + CLI from a spec (OpenSpec change, Markdown spec, Spec Kit feature, or Superpowers plan)
      --no-rebase              Skip rebasing the existing branch onto the default branch before opening its worktree
      --json                   Emit machine-readable JSON
      --dry-run                Preview the added pane's plan without changing anything; the `runs:` line is its pane command
  -h, --help                   Print help
```

**Examples:**
```bash
git paw add feat/new-thing
git paw add feat/api --cli codex
git paw add --from-spec add-export
git paw add feat/api --cli codex --no-rebase
git paw add feat/api --profile routine   # worker profile from [profiles.routine]
git paw add feat/api --json              # report the added agent as JSON
git paw add feat/api --cli codex --dry-run  # preview the pane, change nothing
```

**Previewing an add.** `--dry-run` resolves the add exactly as a real one — the
session and its status, the branch or `--from-spec` spec, the worker and its
CLI, the broker agent-id clash and the agent cap — and refuses in the same cases
with the same error. On success it prints the plan in `start --dry-run`'s shape
and changes nothing: no worktree, rebase, pane, session-file write or broker
contact, and it does not wait on another `add` or `remove` in progress.

```
Dry run — add plan:

  Session:  paw-my-project
  Status:   paused — the agent starts on the next `git paw start`

  feat/x → routine [claude] (.git-paw/worktrees/feat-x)
      runs: claude --model small …
```

The `Status:` line appears only for a paused session. The worker line and the
`runs:` line are built as `start --dry-run` builds them, so both previews of
the same worker match. Like `start --dry-run`, the `runs:` line omits the
session-id arguments the real launch appends.

With `--json`, `add` prints the [`add` document](#git-paw-add---json) instead of
its confirmation line. Progress and warnings stay on stderr, and nothing else changes:
no prompt is added, and a failed `add` leaves stdout empty.

**Worker choice on add.** `--profile` or `--cli` (mutually exclusive); with
`--from-spec`, the spec's `paw_profile` or `paw_cli`; then the session's first
worker — its recorded profile, else its CLI; then `default_profile`; then
`default_cli`. See [Agent Profiles](user-guide/agent-profiles.md).

**Rebase on add.** Like `start`, `add` rebases a branch that already exists onto the default branch before it opens or reuses the worktree; `--no-rebase` skips that and leaves the branch's HEAD unchanged. A branch `add` creates is never rebased, and the rebase runs inside the branch's own worktree, never in the main checkout. When the branch's worktree has uncommitted changes (anything other than git-paw's own `.git-paw/` files), `add` skips the rebase on its own: it prints one notice on stderr naming the branch and `--no-rebase`, attaches the agent on the branch's current HEAD, and does not stash, commit, reset or otherwise touch those changes. The same happens when git cannot report the worktree's status (for example its directory was deleted), with a notice saying the check failed. If a rebase that `add` does attempt fails (for example a conflict), `add` exits non-zero before creating a pane or changing the session, the branch stays at its old HEAD, and the error names `--no-rebase`.

**Swapping a worker's CLI.** Detach the agent but keep its worktree, then attach it again with another CLI:

```bash
git paw remove feat/api --keep-worktree
git paw add feat/api --cli codex --no-rebase
```

`--no-rebase` keeps the worker on its current base in the middle of its task; leave it off if you want the branch brought up to date (a worktree with uncommitted changes is never rebased either way).

Validation happens before any side effect: an unknown `--cli` errors with the detected CLI ids, and an unknown `--from-spec` errors with the discovered spec candidates — no worktree or pane is created in either case.

A branch whose broker `agent_id` is already taken by an agent in the session is refused the same way: the id is the slugified branch name, so `git paw add feat-x` against a session already running `feat/x` fails naming both branches and the shared id `feat-x` rather than attaching a second agent to one inbox. (Only when the broker is enabled; with it off nothing addresses agents by id.)

## `git paw remove`

Detaches a single agent from any active session: closes its tmux pane, re-tiles the grid for the smaller agent count, withdraws the agent from the broker (its watcher stops and the conflict detector forgets it, so the teardown raises no false conflict; an unreachable broker only prints a warning), removes its worktree (reusing `git paw purge`'s per-worktree teardown), and drops it from the session. The other agents are untouched; the orchestrator notices the departure on its next poll (the agent stops heartbeating) and a running drive loop stops driving it on its next sweep.

Safe by default: `remove` refuses to delete a worktree with uncommitted changes — listing the changed files — unless `--force` is passed. `--keep-worktree` detaches the pane and session entry but leaves the worktree and branch on disk (and skips the uncommitted-work check, since nothing is deleted). `git paw remove orchestrator` — and, until 1.0.0, its deprecated spelling `git paw remove supervisor` — is refused before any pane, worktree or session state is touched, with a pointer to `git paw stop`: the orchestrator is the repository-root session, not an agent pane (it runs outside tmux), so `git paw stop` is how you end the whole session. The refusal reads:

```
error: Session: refusing to remove the orchestrator (the repository-root session). To end the whole session, run `git paw stop` (or `git paw purge` to also remove worktrees).
```

Removing the agent whose pane is the last one in a running session's grid — a session with no dashboard pane — is refused the same way, before anything is touched, since closing that pane would end the session or leave only the broker's window with no grid to add agents to. It exits 1, prints no `--json` document, and names the ways to end the session:

```
error: Session: refusing to remove 'feat/a': it has the last pane of session 'paw-repo', and closing it would leave the session without its agent grid. To end the session, run `git paw stop` (keeps worktrees) or `git paw purge` (also removes worktrees).
```

```
Usage: git-paw remove [OPTIONS] <BRANCH>

Arguments:
  <BRANCH>  Branch of the agent to remove

Options:
      --keep-worktree  Leave the worktree + branch on disk; only detach the pane and session entry
      --force          Remove even with uncommitted changes (bypass the safety check)
      --json           Emit machine-readable JSON
  -h, --help           Print help
```

**Examples:**
```bash
git paw remove feat/done-thing
git paw remove feat/wip --force
git paw remove feat/keep --keep-worktree
git paw remove feat/done-thing --json    # report the removal as JSON
```

With `--json`, `remove` prints the [`remove` document](#git-paw-remove---json)
instead of its confirmation lines (including "Keeping worktree on disk"). The
uncommitted-work refusal still applies, and a refused or failed removal leaves stdout empty.

> Both `add` and `remove` operate on every session git-paw builds — every one uses the agent grid, which is the layout that can be re-tiled incrementally. One branch per invocation.
>
> A live session started by an *earlier* git-paw with the whole-window tiled layout is the one exception: it is refused before any worktree, pane or session entry is touched, with an error naming the tiled layout. Stop the session and run `git paw start` to relaunch it in the grid layout, after which `add` and `remove` work normally.

## `git paw finish`

Closes the manual loop `init → start → work → finish`: checks that the branch's worktree is committed, integrates the branch into a target branch, then tears its agent down the way `git paw remove` does — closes its pane, runs `on_remove`, removes its worktree and drops it from the session. An agent of a stopped session is accepted too: there is no pane to close, and the rest of the teardown runs.

- **Target.** `--into <target>` when given, otherwise the repository's default branch. A target that does not exist is created at the branch tip, so the work moves onto a fresh branch (for a pull request). `--into` must be a valid branch name and differ from the branch.
- **Merge policy.** Fast-forward only by default. `[finish] strategy = "merge-commit"` or `--merge-commit` creates a merge commit when the target cannot be fast-forwarded; `--ff-only` overrides the config back. A branch the policy cannot integrate — the target has commits the branch lacks, or the merge conflicts — is refused with **exit code 3** and nothing changes: rebase the branch onto the target and retry.
- **Preconditions.** Runs only from the repository's main working tree, never from an agent worktree. Refuses a worktree with uncommitted changes (git-paw's own managed files excepted, as in `remove`) or whose `HEAD` is not the branch, for example mid-rebase. There is no `--force`: finish never discards work.
- **Other checkouts.** When the target is checked out (normally at the repository root) the merge runs in that checkout, which must have no uncommitted changes to tracked files, so its files follow the ref. Otherwise the ref moves by compare-and-swap; if it moved meanwhile, finish aborts with nothing changed. Finish never switches a checkout, never force-updates a ref and never pushes.
- **Teardown.** Only worktrees recorded in the session are removed; a branch checked out in any other worktree is integrated and its worktree left in place with a note. The branch is deleted only when git-paw created it and the target now contains it. After closing the agent's pane, finish checks the worktree again: if the agent wrote anything after the first check, the worktree and its session entry are kept and the files are listed, so no late work is lost (the integration itself stands; run `git paw remove` once the changes are dealt with).
- **Broker.** When the default branch moves and the session's broker answers, finish publishes one `agent.advanced-main`. No reachable broker is one warning line; the exit status is unaffected.
- **Queue.** Several branches are integrated strictly in the order given, each through the same preconditions, policy and teardown, against the target as the branches before it left it. In a queue, a branch whose worktree has uncommitted changes is skipped untouched instead of stopping the queue. `--verified` (instead of branch names) queues every agent of the live session whose broker status is `verified`, in session order; it needs a reachable broker, and without one it exits 1 and changes nothing. The queue prints one line per branch: `integrated`, `integrated after rebase`, `already integrated`, or `skipped: <reason>`.
- **`--rebase`.** A queued branch the target cannot fast-forward to is rebased onto the target by git-paw only when **all** of these hold: no path changed on the branch since its merge base with the target was also changed on the target (a shared `CHANGELOG.md` or lockfile counts, even when the edits would merge cleanly); `git merge-tree` reports no conflict; a `tasks.md` file is the one exception to both: when each side changed it only by ticking boxes (`- [ ]` to `- [x]`, every other line unchanged), it neither counts as shared nor blocks on a conflict, and the rebase writes it as the union of both sides' ticks, which the rebased branch must carry exactly before it is re-tested; the branch is checked out in a worktree with no uncommitted change to any tracked file; it is not published (no upstream, and no remote-tracking ref holds any of its commits); a live agent's surface is readable and not mid-response, and git-paw holds its claim until the branch is integrated or restored; and `[orchestrator.gates] test_command` is set. The rebase ignores `rebase.autoStash` and `rebase.updateRefs`. The test command then runs in the branch's worktree (killed after 30 minutes), and the target is fast-forwarded to exactly the tested tip. Any failure after the rebase starts — the rebase or tests failing, the branch or target moving meanwhile, the fast-forward failing — returns the branch to its pre-rebase tip with no rebase in progress. Ctrl-C (or SIGTERM/SIGHUP) during the rebase and re-test kills the test command, restores the branch and exits 130 (143, 129); the pre-rebase tip is printed first, so a run killed outright can be undone by hand. Finish never resets a worktree that gained uncommitted tracked changes or moved past the rebased tip; it stops with an error naming the tip instead — so the test command must not modify tracked files or commit, or a failing run stops the queue instead of skipping the branch. Any other branch is skipped untouched.
- **Rebase directives.** Only for a queue: after the whole queue, each skipped branch whose agent has a live surface receives exactly one `agent.feedback` from the root identity — `rebase <branch> onto <target> @ <tip>: <reason>` — so every directive names the target's final tip. Without a reachable broker the directives are printed instead.
- **Merging stays a decision.** The unattended drive loop never runs the queue or moves a target; the orchestrator or you decide when to integrate.

```
Usage: git-paw finish [OPTIONS] [BRANCH]...

Arguments:
  [BRANCH]...  Branches to integrate, in this order

Options:
      --verified       Queue every agent of the live session whose broker status is verified, in session order
      --rebase         Rebase a non-fast-forwardable branch onto the target when it is provably disjoint, re-test it, then integrate it
      --into <TARGET>  Branch to integrate into (default: the repository's default branch); created at the branch tip when missing
      --merge-commit   Create a merge commit when the target cannot be fast-forwarded (overrides [finish] strategy)
      --ff-only        Integrate by fast-forward only (overrides [finish] strategy)
      --json           Emit machine-readable JSON
  -h, --help           Print help (see more with '--help')
```

**Examples:**
```bash
git paw finish feat/export
git paw finish feat/export --into pr/export
git paw finish feat/export --merge-commit
git paw finish feat/export --json    # report the result as JSON
git paw finish feat/a feat/b feat/c  # a queue, in this order
git paw finish --rebase feat/a feat/b  # rebase disjoint branches
git paw finish --verified --rebase   # every verified agent
```

**Exit codes:** `0` every branch integrated (or already integrated) and torn down; `1` a precondition or git failure — a queue stops at that branch and keeps the integrations already made; `2` a usage error (both policy flags, or `--verified` with branch names); `3` a branch refused by the merge policy or skipped by the queue, nothing changed for it.

With `--json`, `finish` prints the [`finish` document](#git-paw-finish---json) — also on a refusal (exit 3), and on an error (exit 1) after the queue processed at least one branch. An error before any branch was processed leaves stdout empty.

## `git paw pause`

Soft-stops the session: detaches the tmux client, stops the broker, and leaves every CLI pane running in the background. Preserves agent conversation state for instant resume via `git paw start`. RAM stays allocated (~300 MB per Claude pane).

Use pause for short breaks (lunch, meetings, end-of-day). For longer breaks, use `git paw stop` to kill the CLIs and release RAM. See [Pause and Resume](user-guide/pause.md) for the full trade-off discussion.

```
Usage: git-paw pause

Options:
  -h, --help  Print help
```

**Example:**
```bash
git paw pause
```

Idempotent: pausing an already-paused or already-stopped session is a friendly no-op.

## `git paw stop`

Kills the tmux session and every CLI pane process, but preserves worktrees and session state on disk. CLI conversation context is lost. Run `git paw start` later to recover the session with fresh CLI processes.

`stop` never prompts for confirmation. Stopping is recoverable: worktrees and session state survive, and `git paw start` recovers the session with fresh processes. Therefore, a confirmation prompt would protect nothing and is not rendered.

```
Usage: git-paw stop

Options:
  -h, --help  Print help
```

**Example:**
```bash
git paw stop
```

## `git paw purge`

Nuclear option: kills the tmux session, removes all worktrees (including any uncommitted changes in them), and deletes session state. When the broker was enabled, also removes that session's `<session_name>.broker.log`. Requires confirmation unless `--force` is used.

Before it asks — and before `--force` acts — purge lists every worktree with
uncommitted changes, with its branch, path and count of changed files. The
prompt defaults to no.

```
Warning: 1 worktree(s) have uncommitted changes that will be lost:
  feat/a  /path/to/repo-feat-a  (5 files)
```

Only a confirmed purge (`git paw purge` answered yes, `--force`,
`--stale --force`) removes a worktree with uncommitted changes. Every other
teardown leaves the whole session in place when one of its worktrees is dirty.

```
Remove all worktrees and session state; keeps branches with unmerged commits

Usage: git-paw purge [OPTIONS]

Options:
      --force      Skip the confirmation prompt; never deletes a branch with unmerged commits
      --stale      Purge only stale sessions (receipt claims active but tmux is gone); live sessions untouched
      --all-repos  With --stale, sweep every repository's stale receipts instead of just the current one
  -h, --help       Print help (see more with '--help')
```

### Which branches purge deletes

Purge deletes a branch only when **git-paw created it** (so a branch that
existed before the session is never touched) **and** its tip is an ancestor of
the default branch — or of the branch it was created from, see below. Each
deletion prints the SHA the branch was at:

```
Deleted branch feat/done-thing (was 1a2b3c4)
```

A branch carrying commits that are in neither — or one whose merge state cannot
be determined, for instance because the default branch cannot be resolved — is
**kept**, with or without `--force`. Only its worktree (including any
uncommitted changes) and the session state go away. Each retained branch is
reported with its tip and the two ways to finish the job by hand:

```
Kept branch feat/wip at 9f8e7d6 (3 commit(s) not in main)
  resume it with: git worktree add '/path/to/worktree' feat/wip
  discard it with: git branch -D feat/wip
```

The discard command is `git branch -d` when git would accept the safe delete
(the branch is already contained in whatever you have checked out) and
`git branch -D` otherwise, so the suggestion always runs.

Every comparison names refs explicitly (`refs/heads/<branch>`). A tag that
happens to share a branch's name therefore cannot answer the merge question on
the tag's history, which would otherwise let a merged tag clear the way for
deleting an unmerged branch.

### Branches created from an integration branch

`git worktree add -b` takes no start point, so a branch git-paw creates starts
at whatever the main checkout has checked out. Launch a wave from an
integration branch and every agent branch inherits that branch's commits.
git-paw records the start point on the session entry, and teardown asks whether
the branch is contained in the default branch **or** in that recorded base —
so work merged into the integration branch is recognised as finished, and a
branch that really is unmerged is counted against the base rather than being
reported with the whole integration backlog folded into its number.

Sessions written before this was recorded carry no base and are compared
against the default branch alone, exactly as they were before.

Before the confirmation prompt, purge lists every branch it is going to keep,
so you see the outcome before agreeing to it. `--force` skips the prompt, not
the retention rule.

`--stale` purges only sessions whose tmux session no longer exists (a stale
receipt). By default the sweep is **scoped to the current repository** — it
never touches a stale receipt belonging to a different repository. Pass
`--all-repos` to broaden the sweep to every repository's stale receipts on
the machine (meaningful only together with `--stale`; used alone it is
rejected with an error). When nothing is stale in scope it exits `0` with a
"No stale sessions to purge." message.

`--stale` never prompts, so a stale session with a worktree that has
uncommitted changes (or whose status cannot be read) is **skipped** and listed,
and the command still exits `0`:

```
Skipped stale session 'paw-x': 1 worktree(s) have uncommitted changes:
  feat/a  /path/to/repo-feat-a  (5 files)
Recover it with `git paw start`, or purge it anyway with `git paw purge --stale --force`.
```

`--stale --force` purges those sessions too, uncommitted changes included.

In every case the live guarantee is fail-safe: a session that is live per the
liveness probe — or whose liveness cannot be positively confirmed (e.g. the
`tmux` binary is unavailable) — is never purged by `--stale`, in the current
repository or any other.

A session stopped with `git paw stop` is never stale, so `--stale` leaves it
alone. Once `git paw remove` has emptied such a session, drop its record with
[`git paw forget`](#git-paw-forget), which keeps every worktree and branch.

**Examples:**
```bash
git paw purge
git paw purge --force
git paw purge --stale               # current repository only
git paw purge --stale --force       # also stale sessions with uncommitted work
git paw purge --stale --all-repos   # every repository on the machine
```

## `git paw forget`

Drops the current repository's session record when its tmux session is gone
and it lists no agents. It is the last step of ending a session without
`git paw purge`:

```bash
git paw stop              # end the tmux session
git paw remove feat/a     # once per agent; refuses a worktree with uncommitted changes
git paw forget            # drop the emptied session's record
```

```
Drop a stopped session's record once it lists no agents; deletes no worktree or branch

Usage: git-paw forget

Options:
  -h, --help  Print help (see more with '--help')
```

**What it removes:** the session file, the per-repo discovery file
(`.git-paw/sessions/<session>.json`), the session's broker log, the session
boot block in `AGENTS.md` and git-paw's post-rewrite hook block — the same
session state a purge removes.

**What it keeps:** every worktree and every branch, including any that an
earlier `git paw remove` kept. It signals no process and never prompts.

**Refusals:** `forget` changes nothing and exits non-zero when:

- the session's tmux session is running, or its liveness cannot be confirmed
  (for example, the `tmux` binary is unavailable) — the error names
  `git paw stop`;
- the session still records agents — the error lists `git paw remove <branch>`
  for each one.

**Exit codes:**

| Code | Meaning |
|------|---------|
| `0` | The session's record was dropped, or the repository has no session (`No session to forget for this repo.`). |
| `1` | Refused, or the session state could not be read or deleted. |

On success it prints `Forgot session '<name>'.`

## `git paw status`

Displays the current session status, branches, CLIs, and worktree paths for the repository in the current directory, and, when the session's broker answers, each agent's state. When the session was launched with the broker, also shows the broker URL and whether it is running (with its agent count and uptime), paused, not responding, or held by another repository's git-paw broker (see [Multi-repo port assignment](configuration/README.md#multi-repo-port-assignment)). The broker is reported **running** only when this repository's broker answers *and* the session's broker host is alive; a process still answering on the port after `git paw stop` is reported as a leftover broker with no live session host, never as running.

```
Usage: git-paw status [OPTIONS]

Options:
      --json        Emit machine-readable JSON
  -h, --help  Print help
```

The status line shows one of:

| Display | Meaning |
|---------|---------|
| 🟢 active | Receipt says active and the tmux session is alive |
| 🔵 paused | Receipt says paused and the tmux session is alive |
| 🟡 stopped | Receipt says stopped, a paused session whose tmux server died, or a session whose tmux session is up but whose agent panes have all exited |
| 🔴 stale | Receipt claims active but the tmux session is gone (a crash or a release-boundary carry-over) |

When every agent pane has exited — the CLIs died and the panes fell back to a
bare shell — the session is `🟡 stopped`, not stale: the tmux session itself is
still running. Status says so with a hint under the status line
(`agent panes exited — run 'git paw start' to recover them`), reports
`Tmux: running`, and sets `"terminal_alive": true` in JSON. `git paw start`
recovers such a session; `git paw purge --stale` deliberately leaves it alone.

A session with **no agent pane at all** — every agent removed with
`git paw remove` — is not "exited": nothing died, its dashboard and broker still
run, so it stays `🟢 active` and `git paw add` refills it.

Each worktree line names the branch, its CLI and its worktree path. When the
session's broker answers, the line also shows the agent's broker-reported phase
(or its status when it reports no phase), how long ago it last reported, and
its pane index (`pane ?` when the pane cannot be resolved):

```
  feat/a → claude (/path/to/repo-feat-a) — running tests, 40s ago, pane 1
  feat/b → claude (/path/to/repo-feat-b) — working, 3m ago, pane 2
```

When the broker does not answer (paused, not running, or no broker), the lines
show only branch, CLI and path. An agent the broker has no record of yet gets no
suffix. This is where agent state lives; the
[dashboard](user-guide/dashboard.md) shows usage and events only.

`🔴 stale` (and the JSON `"stale"` value) means only that the tmux session is
gone. When the status is `🔴 stale`, `git paw start` recovers it on its existing
worktrees, keeping any uncommitted work (see [`git paw start`](#git-paw-start)),
or `git paw purge --stale` clears it. The `--json` output is the [`status` document](#git-paw-status---json):
an object with `schema_version`, `session`, `status`, `terminal_alive`, `broker`,
`worktrees`, `usage_total`, `orchestrator_usage`, `usage_by_profile` and `wave` fields, where `wave` is `null`
unless the session's own broker is reachable (just `{ "schema_version": 1, "session": null }` when the repository has no
session); its `status` field carries the matching lowercase value (`active`,
`paused`, `stopped`, or `stale`).

`terminal_alive` reports whether the session's terminal session exists. It is
`true` for a session whose agent CLIs have all exited while the terminal session
is still up. **`tmux_running` was removed in 0.21.0** and `terminal_alive`
replaces it, with the same value.

`broker` is `null` when the session recorded no broker. Otherwise it is
`{ "url", "state" }`, where `state` is `running`, `paused`, `not_responding`, or
`foreign` (the port is held by another repository's git-paw broker). The same
probe decides it as the human `Broker:` line, so a leftover broker
answering after `git paw stop` is `not_responding`, never `running`.

When the session's broker reports the wave as **stalled**, status prints one
extra line under the `Broker:` line naming how long nothing has progressed:

```
  ↳ wave stalled — no progress for 3h12m
```

Nothing extra is printed when the wave is not stalled. "Progress" is a wave
phase advancing or a branch tip moving, and nothing else — see
[Wave staleness](user-guide/coordination.md#wave-staleness) for the full rule
and `[broker] wave_stall_minutes` for the threshold.

`--json` is not conditional: whenever a broker is reachable, its `wave` object
(`last_progress_unix_secs`, `idle_seconds`, `stall_threshold_seconds`,
`stalled`) is always included, stalled or not. Otherwise `wave` is `null`.

Each entry in `--json`'s `worktrees` array carries:

| Field | Type | Meaning |
|-------|------|---------|
| `branch` | string | The agent's branch name. |
| `cli` | string | The CLI id assigned to this worktree. |
| `profile` | string or `null` | The [worker profile](user-guide/agent-profiles.md) the worker was launched with, or `null` for a plain CLI. |
| `worktree_path` | string | Absolute path to the worktree. |
| `cli_session_id` | string or `null` | The session identifier git-paw assigned this worker's CLI at launch, or `null` when the CLI has no assignment template. Resume it by hand with the CLI's own resume flag (e.g. `claude --resume <id>`), or let `git paw start` do it automatically on recovery. |
| `usage` | object or `null` | The worker's attributed token usage, or `null` when it is unknown (the CLI declares no usage source, the session has no assigned id, or its report cannot be read). Unknown is not zero. |
| `agent` | object or `null` | The agent's broker-reported state: `status` (string), `phase` (string or `null`), `last_seen_seconds` (integer: seconds since it last reported) and `pane_index` (integer, or `null` when its pane cannot be resolved). `null` when the broker does not answer or has no record of the agent. |

A `usage` object carries `input_tokens`, `output_tokens`, `cache_read_tokens`
and `cache_write_tokens` (integers), plus `cost`: a number in the CLI's own
currency when the CLI itself reports one, otherwise `null`.

`usage_total` has the same fields, summed over the workers currently in the
session whose usage is known, plus `tokens` — `input + output + cache-read +
cache-write`, computed with the same formula as `[drive]
budget_max_tokens` but over the current workers only (the drive loop's cap also
keeps the spend of removed workers and of its headless runs) — and
`unknown_workers`: how many workers it does not cover. Its `cost` is `null`
unless every known worker reports one. The totals exclude your own
interactive session; see
[Usage and the budget guardrail](user-guide/supervisor.md#usage-and-the-budget-guardrail).
Each `--json` call reads every worker's transcripts in full.

```json
"usage": {"input_tokens": 5, "output_tokens": 150, "cache_read_tokens": 2500, "cache_write_tokens": 520, "cost": null},
"usage_total": {"input_tokens": 5, "output_tokens": 150, "cache_read_tokens": 2500, "cache_write_tokens": 520, "cost": null, "tokens": 3175, "unknown_workers": 1}
```

`orchestrator_usage` covers the headless orchestrator invocations the
unattended drive loop started and recorded in the session file. It is `null`
when the session records none. Otherwise it carries `invocations` (how many
were recorded), their summed known `input_tokens`, `output_tokens`,
`cache_read_tokens`, `cache_write_tokens` and `tokens` (the same four-kind
sum), `cost` (their summed cost, or `null` unless every invocation with known
usage reports one, as in `usage_total`) and `unknown_invocations` (how many it does not cover, including any
invocation whose CLI assigns no session id). `usage_total` never includes
these figures; the [dashboard](user-guide/dashboard.md) shows both.

```json
"orchestrator_usage": {"invocations": 2, "input_tokens": 40, "output_tokens": 10, "cache_read_tokens": 0, "cache_write_tokens": 0, "cost": null, "tokens": 50, "unknown_invocations": 0}
```

`usage_by_profile` breaks the spend down by [agent profile](user-guide/agent-profiles.md):
an object keyed by profile name whose values carry `kind` (`worker` or
`delegate`), `workers` and `delegate_runs` (counts), `usage` (the sum of their
known usage, in the fields of a worktree's `usage` object, or `null` when none
is known) and `unknown` (how many have unknown usage). Workers count by their
recorded profile; delegate runs count from `.git-paw/logs/delegates/runs.jsonl`
runs that started at or after the session's creation. Workers without a
profile do not appear, and with no profile in use it is `{}`. It is an
additive breakdown: `usage_total` keeps counting the workers only, profiled or
not, and no delegate spend.

The human-readable table (no `--json`) never shows `cli_session_id` or usage —
they are operator/tooling data surfaced only in JSON (and usage on the
[dashboard](user-guide/dashboard.md)).

**Example:**
```bash
git paw status
git paw status --json
```

## `git paw delegate`

Runs a [delegate profile](user-guide/agent-profiles.md#delegate-profiles)
(`[profiles.<name>]` with `kind = "delegate"`) once, non-interactively, at the
repository's main working tree, and prints its result: the delegate's
standard output, capped at 64 KiB with a final line naming the full run log.

```
Usage: git-paw delegate [OPTIONS] <NAME|--list>

Arguments:
  [NAME]  Delegate profile to run ([profiles.<name>] with kind = "delegate")

Options:
      --task <TEXT>  Task for the delegate (read from standard input when absent)
      --list         List the configured delegate profiles
  -h, --help         Print help
```

The task travels on the delegate's standard input — after the bundled
delegate framing and the profile's rendered role skill — never on its command
line; without `--task` it is read from standard input to end of file. An
empty task is refused. `--list` prints every delegate profile with its
description, CLI, role skill, approval level, and whether its CLI has a
headless form; worker profiles are not listed.

The run is refused, with nothing spawned, from a linked worktree, inside
another delegate run (`GIT_PAW_DELEGATE` set), for a name that is no delegate
profile, for an unavailable CLI, for a CLI without a headless form (naming
`[clis.<cli>].headless_args`), when the profile's level would switch a
declared native sandbox off, and when admission fails: at most four `manual`
runs at once, and an `auto` run only alone — refused immediately, never
queued.

Exit status is `0` only when the delegate exited `0` within its
`timeout_seconds` (default 600); a timeout kills its whole process group.
Every run writes `.git-paw/logs/delegates/<run>.log` (stderr, then the full
stdout) and appends one metadata line — profile, CLI, session id, start time,
duration, outcome — to `.git-paw/logs/delegates/runs.jsonl`.

**Examples:**
```bash
git paw delegate --list
git paw delegate explorer --task "map the config loader"
echo "audit feat/x at abc123, change add-x" | git paw delegate spec-audit
```

## `git paw attach`

Reattaches the current terminal to the tmux session running for the repository in the current directory, resolving the session the same way `git paw status` does (by repository path). Equivalent to `tmux attach -t paw-<project>`, without needing to know or type the exact session name.

```
Usage: git-paw attach

Options:
  -h, --help  Print help
```

Exits with an actionable error when no session is running for this repo — run `git paw start` to launch one.

**Example:**
```bash
git paw attach
```

Note the distinction from session revival: `attach` reattaches to an already-running session; `git paw start` is what recovers a stopped/crashed session or launches a new one.

## `git paw list-clis`

Shows all AI CLIs found on PATH (auto-detected) and any custom CLIs registered in your config.

```
Usage: git-paw list-clis [OPTIONS]

Options:
      --json  Emit machine-readable JSON
  -h, --help  Print help
```

**Examples:**
```bash
git paw list-clis
git paw list-clis --json
```

With `--json`, `list-clis` prints the [`list-clis` document](#git-paw-list-clis---json).
When no CLI is found, its `clis` array is empty and the command exits 0. The
human output's install hint is not part of the JSON.

## `git paw add-cli`

Adds a custom CLI to your global config (`~/.config/git-paw/config.toml` on Linux, `~/Library/Application Support/git-paw/config.toml` on macOS — see [Config File Locations](configuration/README.md#config-file-locations)). The command can be an absolute path or a binary name on PATH; a binary name is resolved to its absolute path when it is registered.

```
Usage: git-paw add-cli [OPTIONS] <NAME> <COMMAND>

Arguments:
  <NAME>     Name to register the CLI as
  <COMMAND>  Command or path to the CLI binary

Options:
      --display-name <DISPLAY_NAME>  Display name shown in prompts
  -h, --help                         Print help
```

**Examples:**
```bash
git paw add-cli my-agent /usr/local/bin/my-agent
git paw add-cli my-agent my-agent --display-name "My Agent"
```

## `git paw remove-cli`

Removes a custom CLI from your global config. Only custom CLIs can be removed — auto-detected CLIs cannot.

```
Usage: git-paw remove-cli <NAME>

Arguments:
  <NAME>  Name of the custom CLI to remove

Options:
  -h, --help  Print help
```

**Example:**
```bash
git paw remove-cli my-agent
```

## `git paw setup-cli`

Writes git-paw's setup items into an AI CLI's own settings, so the CLI stops
prompting for git-paw's helper-script calls. **Running this command is the
consent** — nothing else in git-paw ever writes those settings. See
[Per-CLI Setup](user-guide/cli-setup.md) for the grant table, the protection
rules and the residual risks.

```
Usage: git-paw setup-cli [OPTIONS] <--allowlist|--trust|--hooks|--undo> <CLI>

Arguments:
  <CLI>  CLI identity to set up (a detected CLI or a [clis.<name>] key)

Options:
      --allowlist  Pre-approve git-paw's own helper-script calls, with the rules
                   that stop an agent rewriting what they run
      --trust      Pre-accept the repository as a trusted folder (not supported
                   by any CLI yet)
      --hooks      Install git-paw's lifecycle hooks (not supported by any CLI yet)
      --dry-run    Print the plan and exit without writing anything, even with --yes
      --yes        Apply the printed plan without asking for confirmation
      --undo       Remove the entries git-paw recorded for this CLI, limited to the
                   named items when item flags are given
  -h, --help       Print help
```

At least one of `--allowlist`, `--trust`, `--hooks` or `--undo` is required.
Run it from the repository's main checkout; it refuses to run from a linked
worktree.

**Exit codes:**

| Code | Meaning |
|---|---|
| `0` | The plan was applied, there was nothing to do, or `--dry-run` printed it. |
| `1` | Refused: an unknown CLI, a linked worktree, an unsafe target (tracked, symlinked, malformed JSON, a wrong-typed key), or a target that changed between planning and writing. |
| `2` | Nothing attempted: no item flag, a requested item that is not supported, an item whose facts are unverified, a declined confirmation, or no terminal and no `--yes`. |

**Examples:**
```bash
# Print the plan and write nothing
git paw setup-cli claude --allowlist --dry-run

# Apply it, confirming on a terminal
git paw setup-cli claude --allowlist

# Apply it without a prompt
git paw setup-cli claude --allowlist --yes

# Remove exactly what git-paw added
git paw setup-cli claude --undo --yes
```

## `git paw replay`

Show what each agent did in a session, and when: a timeline built from the
session record that [session logging](user-guide/session-logging.md) writes.

```
Usage: git-paw replay [OPTIONS] [AGENT]

Arguments:
  [AGENT]  Agent to show (branch, agent id or capture-file name); all agents when omitted

Options:
      --list               List the session records, newest first
      --session <SESSION>  Session record, or session name for its latest record (defaults to most recent)
      --json               Print the timeline or the --list listing as JSON
      --raw                Write the agent's captured terminal output unmodified (escape sequences included)
      --cast               Play the agent's terminal recording at its recorded pace through asciinema
  -h, --help               Print help (see more with '--help')
```

The timeline starts with a header naming the record and its start time, then
prints one line per entry: its local time, its agent id (or `session`), its
kind, and a one-line summary. Entries come from four sources, oldest first:

- **session**: the session starting and ending, agents attaching and detaching
  (`started`, `ended`, `attached`, `detached`);
- **broker**: every coordination message, labelled by type (`status`,
  `artifact`, `question`, ...). A run of identical status heartbeats from one
  agent collapses into one line ending `(xN)`;
- **commit**: each commit an agent made after it attached, as short SHA and
  subject, timed by author date. It is read from git, so it survives `finish`
  and `purge`;
- **transcript**: the agent CLI's own transcript, read in place (Claude Code
  today): each prompt's and assistant message's first line, and each tool call's
  name and target. Tool results are never shown.

Text from agents, commits and transcripts is stripped of escape and control
sequences. A source that contributed nothing (a CLI with no transcript, a
transcript the CLI deleted, a branch that no longer resolves) gets a note on
stderr.

`<agent>` matches a recorded agent's branch name, its agent id, or its
capture-file name (`/` becomes `--`), so `feat/add-auth`, `feat-add-auth` and
`feat--add-auth` select the same agent; a partial name does not match. With
`<agent>`, only that agent's entries and the session's own are shown.

`--session` takes a record name (`paw-my-project-20261018T100000Z`) or a
session name, which selects that session's newest record.

`--raw` writes the agent's captured terminal output exactly as recorded, escape
sequences included, so it can drive your terminal. It replaces `--color`,
which is removed: `git paw replay <agent> --raw | less -R` shows what
`--color` showed. A legacy record (from before per-run records, with no
manifest) has no timeline, but `--raw` still reads its captures. From a timed
`.cast` recording, `--raw` writes the recorded output without its timing.

`--cast` plays the agent's recording in your terminal at its recorded pace by
running `asciinema play <file>`, so `asciinema` must be on `PATH`; without it,
the command fails and names the `.cast` file, which any asciinema v2 player can
play. A capture from before timed recording (`.log`) has no timing: `--cast`
refuses it and suggests `--raw`. Playback writes the recorded escape sequences
to your terminal, so play only recordings of your own sessions. See
[Animated replay](user-guide/session-logging.md#animated-replay).

**Examples:**
```bash
# The latest session, every agent
git paw replay

# One agent
git paw replay feat/add-auth

# List the session records
git paw replay --list

# The latest record of a named session
git paw replay --session paw-my-project

# The timeline as JSON
git paw replay --json

# The raw terminal capture, in colour
git paw replay feat/add-auth --raw | less -R

# Play the agent's screen back as it happened
git paw replay feat/add-auth --cast
```

## `git paw approvals`

Report the permission prompts the `--unattended` drive loop escalated for a
human decision during a session, sorted by how often each recurred. Attended
sessions run no drive loop and record nothing, though this command still reads
any log an earlier unattended run left behind. See
[Manual approvals](user-guide/supervisor.md#manual-approvals) for the full
workflow.

```
Usage: git-paw approvals [OPTIONS]

Options:
      --session <SESSION>  Session to read from (defaults to the active session)
      --limit <LIMIT>      Show at most N patterns (top N by count)
      --json               Emit machine-readable JSON
  -h, --help               Print help
```

Each row carries a `SUGGEST` hint naming which of the agent CLI's own
allowlists could absorb the pattern — `project allowlist` for project-specific
patterns (a `./`-rooted script, or the project/branch name), `user allowlist`
otherwise. The hint is a starting point; the command never edits any settings
file for you.

A claude-family worker does not read your user allowlist: it launches with only
the project and local setting sources, so a user-allowlist rule reaches it only
when its `[clis.<name>]` entry sets `inherit_operator_config = true` (see
[what a worker inherits](user-guide/security-posture.md#what-a-worker-inherits-from-you)
and [Customising Workers](user-guide/customising-workers.md)).
To stop a worker prompting, put the rule in the project-local allowlist, which
[`git paw setup-cli`](user-guide/cli-setup.md) writes.

**Examples:**
```bash
# Active session, text table
git paw approvals

# Machine-readable JSON
git paw approvals --json

# A specific session
git paw approvals --session paw-my-project

# Top 5 patterns by count
git paw approvals --limit 5
```

The `--json` output is the [`approvals` document](#git-paw-approvals---json):
a `{ "schema_version", "session", "approvals": [...] }` object where each
entry carries `pattern`, `count`, `suggested_target`, `first_seen`, and
`last_seen`. An empty or missing log yields an empty `approvals` array.

## `git paw mcp`

Starts a [Model Context Protocol](https://modelcontextprotocol.io/)
(MCP) server on stdin/stdout so any MCP-aware client (Claude Desktop, Cursor,
ChatGPT Desktop, Windsurf, VS Code MCP) can query this repository's read-only
state: agent coordination intents/conflicts, governance docs, specs and tasks,
session status and learnings, agent skills, git context, source browsing
(`list_files`, `read_file`, `search_code` over the local working tree), and the
repository's own README and documentation.

The write surface is bounded: four publish tools for an agent's boot events,
publishing as the calling session only; and, for a server started in the
repository's main working tree only, the session lifecycle tools
(`start_session`, `pause_session`, `stop_session`, `purge_session`) and the
verdict tools (`publish_verified`, `publish_feedback`). A server in an agent's
worktree neither lists nor runs those. See the
[MCP Server guide](user-guide/mcp.md).

The server is client-spawned and one-shot: the MCP client owns the process
lifecycle and the server exits when stdin is closed. It runs **standalone** — no
tmux session, broker, or orchestrator is required. When a data source is
unavailable (no broker, no session, no governance config) tools return
well-formed empty/null results rather than errors.

```
Usage: git-paw mcp [OPTIONS]

Options:
      --repo <PATH>      Repository to serve (overrides current-directory discovery; required for Claude Desktop)
      --log-file <PATH>  Also write tracing output to this file (stderr is always used)
  -h, --help             Print help
```

Repository resolution: `--repo` wins; otherwise the nearest ancestor of the
current directory containing `.git` is used (worktrees resolve to their own
root). Clients that spawn servers from a fixed directory — notably Claude
Desktop, which launches from its app-support directory — **must** pass `--repo`
with an absolute path.

`--log-file` tees tracing diagnostics to a file in addition to stderr; stdout
always stays reserved for the JSON-RPC stream.

**Claude Desktop config** (`claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "git-paw": {
      "command": "git",
      "args": ["paw", "mcp", "--repo", "/absolute/path/to/your/repo"]
    }
  }
}
```

**Examples:**
```bash
git paw mcp
git paw mcp --repo /path/to/repo
git paw mcp --repo /path/to/repo --log-file /tmp/git-paw-mcp.log
```

## `git paw doctor`

Runs preflight checks over the environment, configuration, repository and
session state and prints a grouped report answering "why won't it launch?".

```
Usage: git-paw doctor [OPTIONS]

Options:
      --json  Emit machine-readable JSON
      --live        Also run the live session-lifecycle smoke check (slower; needs tmux)
      --cli <NAME>  With --live, also launch this AI CLI at manual in a throwaway repository and check its version, readiness, liveness and exit (repeatable; runs the CLI with your environment, so it may write its own state)
      --fix         Repair git-paw's own session records (session file, discovery file, stale git-paw worktree registrations, leftover temp files); never deletes worktrees or branches or touches processes
  -h, --help        Print help
```

Checks are grouped under **Environment**, **CLIs**, **Config**, **Spec system**,
**Bundled scripts**, **Broker**, **Coordination**, **Session**, and **Hygiene**.
The **Coordination** group (ids `coordination.*`) reports the default start
mode and, when it is coordinated, whether each `[orchestrator.gates]` command
resolves to a binary on `PATH`, whether `sweep.sh` is installed, and whether a
`[drive] budget_max_cost` cap can ever fire.
The **CLIs** group's `clis.worker-user-settings` check is `⚠` when
`CLAUDE_CONFIG_DIR` names a folder whose `settings.json` a claude-family worker
CLI without `inherit_operator_config = true` will not read (workers launch with
`--setting-sources project,local`), `○` when no worker CLI is claude-family,
and `✓` otherwise; see
[Customising Workers](user-guide/customising-workers.md#when-doctor-flags-a-worker-folder).
The **CLIs** group also has one informational `✓` per detected CLI, id
`clis.support-<cli>`, naming its tier in the
[support matrix](supported-clis.md), the version it was verified against and
the date, or that it is not yet audited or is a custom CLI. It reads only
compiled data; no CLI is run.
Each reports `✓` (pass), `⚠` (warning), `✗` (failure), or `○` (skipped: not
evaluated), and every non-`✓` check prints an actionable remedy on its own `↳`
line. When the configuration cannot be loaded, the groups that depend on it
report one `○` "not evaluated" check each instead of describing the built-in
defaults.

Doctor **diagnoses the environment**; to validate the configuration files
themselves, run [`git paw config check`](#git-paw-config-check).

The **Session** group reconciles the repository's session record with what is
running: one check per drift kind (ids `session.<kind>`) — a terminal session
gone while recorded active or paused (`session.gone`), exited agent CLIs
(`session.agents-exited`), missing recorded worktrees
(`session.worktree-missing`), stale git-paw worktree registrations
(`session.registration-stale`), agents without a live pane
(`session.surface-missing`), untracked directories under `.git-paw/worktrees/`
(`session.untracked-worktree`), an unreachable broker
(`session.broker-unreachable`), a broker answering for another repository
(`session.broker-foreign`, ✗), a stale discovery file
(`session.discovery-stale`), leftover temp files (`session.temp-leftover`) and a
session file from a newer schema (`session.newer-schema`, ✗). With no session it
is one informational `✓` (`session.none`). **Hygiene** checks the `.gitignore`
entries and the orchestrator pointer only.

Without `--fix`, doctor is **read-only** — no file, config, session, worktree
registration or other persistent state is created, modified, or deleted.

`--fix` repairs **only git-paw's own session records**, exactly:

- a session recorded `active` or `paused` whose terminal session is gone is
  marked `stopped`, so `git paw start` recovers it (crash recovery is
  `git paw doctor --fix` then `git paw start`);
- once the terminal session is gone, the record entries and discovery-file rows
  of worktrees whose directories no longer exist are dropped;
- `git worktree prune` runs only when every registration its dry run would
  remove is git-paw-owned (recorded, or under `.git-paw/worktrees/`);
- a live session's discovery file is rewritten from the record and its panes;
- the session's own `<session>.json.*.tmp` files older than 60 seconds are
  deleted.

Session-file and discovery-file changes are made under the session lock. `--fix`
never deletes or moves a worktree or branch, never starts, stops, or signals a
process, never edits configuration, never prunes a registration git-paw does not
own, and never acts on another repository's session; every other finding stays
report-only. It prints each repair (`fixed:`, `skipped:` with the reason,
`failed:` with the error), re-runs the Session group, and exits from the
re-check; a failed repair does not stop the others.

**Exit behaviour:**

- Exits non-zero when any check is `✗`.
- Exits `0` when the worst status is `⚠` or better (a `○` check never counts)
  — a warning alone never blocks, so doctor works as a pre-launch or CI gate that fails only on true
  blockers.
- `--json` shares the identical exit-code contract and suppresses the human
  rendering; stdout is the [`doctor` document](#git-paw-doctor---json), with a
  top-level `schema_version` and `status` and a `checks` array whose entries
  carry `id`, `group`, `name`, `status`, `detail`, and `remedy`. A check's
  `status` is `ok`, `warn`, `fail`, or `skipped` (not evaluated). The overall
  `status` is computed over the evaluated checks only, so a skipped check never
  changes it or the exit code. A `repairs` key is always present: `null` without
  `--fix`, otherwise the repairs array, with the Session checks as the re-check.
  A `support` array has one entry per detected CLI: `binary`, `tier`
  (`launch-only`, `supported`, `first-class`, or `null`), `verified_version`,
  `verified_on` (each `null` when unaudited) and `custom`.

`--live` appends a **Live smoke** group carrying the verdict of the full
session lifecycle (`start` → `add` → `remove` → `stop`) run against an isolated
throwaway repository and a dummy CLI — the same harness `git paw selftest`
drives. It is the only arm that writes anything, and only inside its own
`.git-paw/tmp/` sandbox, which it removes afterwards.

`--cli <name>` (only with `--live`, repeatable) also launches each named CLI
at `manual`, with no boot block or prompt, in its own throwaway repository on
a private tmux server, and reports five checks, ids
`live-smoke.cli-<name>-{detection,launch,readiness,liveness,exit}`: its
version against the matrix's verified version, the launch, readiness under
its own profile, the foreground process read as alive, and exit on interrupt
and end-of-input. It runs the CLI with your environment, so the CLI may write
its own state (history, caches) as it would on any start. A missed readiness
marker is `⚠`; a CLI with no profile of its own says readiness was not
verified.

**Examples:**
```bash
git paw doctor
git paw doctor --fix
git paw doctor --json
git paw doctor --live
git paw doctor --live --cli claude
```

See the [Doctor chapter](user-guide/doctor.md) for the full check catalogue.

## `git paw config check`

Validates the configuration files. It reads the global config
(`~/.config/git-paw/config.toml` on Linux, `~/Library/Application Support/git-paw/config.toml`
on macOS — see [Config File Locations](configuration/README.md#config-file-locations))
and the repository's `.git-paw/config.toml`,
each only if present, and checks each file on its own without merging them.
It never creates, modifies or deletes a file.

```
Usage: git-paw config check [OPTIONS]

Options:
      --strict  Exit 1 when any warning is found, not only on errors
      --json    Emit machine-readable JSON
  -h, --help    Print help
```

`config check` **validates** the configuration files; [`git paw doctor`](#git-paw-doctor)
**diagnoses** the environment (tools, CLIs, broker, scripts) and runs the same
validator for its Config group. `config check` needs no tmux and no installed
CLI, so it is safe to run in CI.

Each finding names its file, the key it concerns, a severity and a remedy.

| Severity | Findings |
|----------|----------|
| error | TOML syntax and type errors, with line and column; values git-paw rejects when loading (for example an unknown `approval_args` level); a version-1 key set beside its version-2 spelling; a `[supervisor]` table in a file declaring `version = 2`; a config `version` this git-paw cannot read |
| warning | keys git-paw does not recognise (an explicitly empty table or list is never flagged); each version-1 `[supervisor]` key, with its version-2 name (see [Migrating from `[supervisor]`](configuration/README.md#migrating-from-supervisor)); deprecated tables, once per table (`[supervisor.auto_approve]` and `[supervisor.common_dev_allowlist]`, deprecated in 0.17.0, have no effect); a `default_cli` or `default_spec_cli` that is neither a built-in CLI nor defined under `[clis]` in the same file; `[worktree.ports]` stride problems |

A file that is not valid TOML gets only its syntax error; the other file is
still validated. A missing file is reported as not present, not as a finding.

**Exit behaviour:** `0` when no file has an error, `1` when any file has one.
With `--strict` a warning also exits `1`. `--json` prints the
[`config check` document](#git-paw-config-check---json) even when it reports
errors, then exits with the same status.

**Examples:**
```bash
git paw config check
git paw config check --strict
git paw config check --json
```

## `git paw config migrate`

Rewrites a version-1 config file — one that declares `version = 1` or no
version — in the version-2 layout, so it stops warning on every load. By
default it migrates the repository's `.git-paw/config.toml`; `--path` names
another file, such as the user-level config
(`~/.config/git-paw/config.toml` on Linux,
`~/Library/Application Support/git-paw/config.toml` on macOS).

```
Usage: git-paw config migrate [OPTIONS]

Options:
      --dry-run      Print the change as a unified diff and write nothing; same exit codes
      --path <FILE>  Migrate this file instead of the repository's .git-paw/config.toml, e.g. the user-level config
  -h, --help         Print help
```

The rewrite applies the same mapping git-paw applies in memory on every load
(see [Migrating from `[supervisor]`](configuration/README.md#migrating-from-supervisor)):

- each `[supervisor]` key and sub-table moves to `default_mode`,
  `[orchestrator]`, `[orchestrator.gates]`, `[workers]` or `[drive]`;
- the deprecated `[supervisor.auto_approve]` and
  `[supervisor.common_dev_allowlist]` tables are dropped;
- an approval value `"auto"` is written as `"accept-edits"`, which is what
  version 1 meant by it, and an `approval_args` key `auto` is copied to
  `accept-edits`;
- `[dashboard] enabled = true` is written where version 1 implied it;
- `version = 2` is set at the top of the file.

The rewritten file loads to the same configuration as the original. Comments,
blank lines and the order of untouched keys are kept; a comment above a moved
key or table moves with it, and a comment inside a dropped table goes with
the table. The file is replaced atomically. Loading a config never rewrites
it: only this command does.

**Output:** one line naming the file and each path it moved, dropped or
rewrote. A file that already declares `version = 2` gets one line saying so
and is left untouched, so a second run changes nothing. With `--dry-run` the
command prints a unified diff between the file as it is and as it would be
written, labelled with the file path, and writes nothing.

**Exit behaviour:** `0` when the file was migrated or there was nothing to do;
`1`, with the reason on stderr and nothing written, when the file is missing,
does not parse, declares a version this git-paw cannot read, sets a version-1
key together with its version-2 key, or has a `[supervisor]` table in a
version-2 file. `--dry-run` uses the same exit codes.

**Examples:**
```bash
git paw config migrate --dry-run
git paw config migrate
git paw config migrate --path ~/.config/git-paw/config.toml
```

## `git paw completions`

Generates a shell-completion script from the clap command definition and prints it to stdout, for installation through the shell's standard completion mechanism.

```
Usage: git-paw completions <SHELL>

Arguments:
  <SHELL>  Shell to generate completions for [possible values: bash, elvish, fish, powershell, zsh]

Options:
  -h, --help  Print help
```

An unsupported shell argument is rejected by clap with an actionable error naming the supported values.

**Examples:**
```bash
git paw completions bash > /etc/bash_completion.d/git-paw
git paw completions zsh > "${fpath[1]}/_git-paw"
git paw completions fish > ~/.config/fish/completions/git-paw.fish
```

See [Installation](installation.md#shell-completions) for shell-specific setup.

## `git paw selftest`

> **Internal diagnostic (hidden from the command list).** `selftest` is the
> **live** arm of `git paw doctor` — reachable directly for dogfooding and CI,
> or through `git paw doctor --live`, which folds its verdict into the grouped
> report.

Runs an isolated, end-to-end session-lifecycle smoke check — the shipped form
of the dogfood isolation recipe — so the orchestration plumbing can be verified
anywhere, including CI, without a real LLM backend or an interactive terminal.

```
Usage: git-paw selftest

Options:
  -h, --help  Print help
```

The harness drives `start` → `add` → `remove` → `stop` against a throwaway
repository and a dummy CLI (`cat`), observing that the agent roster grows on
`add` and shrinks on `remove`. It takes no arguments.

Every external resource is isolated so the run never disturbs live work:

- a **private tmux socket** (a per-run `TMUX_TMPDIR`, with `TMUX`/`TMUX_PANE`
  stripped from every child) — your default tmux socket is untouched;
- an **OS-assigned ephemeral broker port** (`bind 127.0.0.1:0`), so concurrent
  runs never collide on the broker port;
- an **isolated `HOME`**, so your real sessions directory is never written;
- a **throwaway git repository** under `.git-paw/tmp/`, swept clean before the
  run and removed on both the success and failure paths.

**Exit behaviour:**

- Exits `0` and prints `selftest passed` when the full lifecycle completes.
- Skips with `selftest skipped: tmux not available` and exits `0` when tmux is
  not on `PATH` (CI runners have tmux, so a skip never silently passes there).
- Exits non-zero and names the failing step (e.g. `selftest failed at step
  'add': …`) only on an actual lifecycle failure.

**Example:**
```bash
git paw selftest
```

See the [Selftest chapter](user-guide/selftest.md) for the full isolation recipe
and how the harness closes the deferred live-verification of add/remove roster
transitions.

## Machine-readable output

The commands below accept `--json`, and they all follow one contract, so scripts, CI and
external orchestrators can read git-paw's results across releases:

- stdout carries exactly one JSON object followed by a newline, and nothing
  else. Progress, hints and warnings go to stderr or are suppressed.
- The object has a top-level integer `schema_version`, currently `1`.
- Keys are snake_case. A key the document names is `null` when it has no value,
  not left out.
- The output never contains ANSI or other terminal escape sequences, whatever
  the terminal, `NO_COLOR` or TTY state.
- The exit code is the same as in human mode. A failing command prints nothing
  on stdout and its usual error on stderr. `doctor` and `config check` are the
  exceptions: a failing check or an error finding is data, so they print their
  full document and then exit non-zero.
- Whitespace is not part of the contract.

**Additive evolution.** Within a `schema_version`, a document only gains keys.
An existing key is never removed or renamed, and its type and meaning never change. An
incompatible change bumps `schema_version`. Consumers must ignore keys they do
not recognise.

The `--json` roster is `status`, `doctor`, `approvals`, `add`, `remove`,
`list-clis`, `config check`, `finish`, and `replay`.

### `git paw status --json`

```json
{"schema_version": 1, "session": "paw-my-project", "status": "active",
 "terminal_alive": true, "broker": {"url": "http://127.0.0.1:9119", "state": "running"},
 "worktrees": [{"branch": "feat/x", "cli": "claude", "profile": null,
   "worktree_path": "/path/to/my-project-feat-x", "cli_session_id": null, "usage": null,
   "agent": {"status": "working", "phase": null, "last_seen_seconds": 12, "pane_index": 0}}],
 "usage_total": {"input_tokens": 0, "output_tokens": 0, "cache_read_tokens": 0,
   "cache_write_tokens": 0, "cost": null, "tokens": 0, "unknown_workers": 1},
 "orchestrator_usage": null, "usage_by_profile": {}, "wave": null}
```

With no session it is `{"schema_version": 1, "session": null}`. See
[`git paw status`](#git-paw-status) for every field. `tmux_running` was removed
in 0.21.0; read `terminal_alive` instead.

### `git paw doctor --json`

```json
{"schema_version": 1, "status": "warn",
 "checks": [{"id": "environment.tmux", "group": "Environment", "name": "tmux",
   "status": "ok", "detail": "tmux 3.4 (/usr/bin/tmux)", "remedy": null}]}
```

Each check's `id` is a stable `<group>.<check>` identifier (lowercase letters,
digits and hyphens), unique within the report. Rewording a check's `name`,
`detail` or `remedy` never changes it. A check's `status` is `ok`, `warn`, `fail`, or
`skipped`; the overall `status` is never `skipped`.

`git paw doctor --fix --json` adds a `repairs` array, one entry per repair
attempted or skipped:

```json
{"repairs": [{"id": "session.gone", "action": "mark-stopped",
  "target": "paw-my-project", "outcome": "applied",
  "detail": "status active → stopped"}]}
```

`action` is `mark-stopped`, `drop-worktree-entry`, `prune-registrations`,
`rewrite-discovery` or `delete-temp-file`; `outcome` is `applied`, `skipped` or
`failed`. Without `--fix`, `repairs` is `null`.

### `git paw approvals --json`

```json
{"schema_version": 1, "session": "paw-my-project",
 "approvals": [{"pattern": "cargo test", "count": 3,
   "suggested_target": "user-allowlist",
   "first_seen": "2026-11-01T10:00:00Z", "last_seen": "2026-11-02T09:00:00Z"}]}
```

### `git paw add --json`

```json
{"schema_version": 1, "session": "paw-my-project", "branch": "feat/x",
 "agent_id": "feat-x", "cli": "claude",
 "worktree_path": "/path/to/my-project-feat-x", "paused": false,
 "dry_run": false, "launch_command": "claude --permission-mode auto"}
```

`agent_id` is the branch's broker id. `paused` is `true` when the agent joined a
paused session and starts on `git paw start`. `launch_command` is the command the
new pane runs. With `--dry-run`, `dry_run` is `true`, nothing is attached,
`worktree_path` is the absolute path the worktree would be created at, and
`launch_command` is the command the `runs:` line shows.

### `git paw remove --json`

```json
{"schema_version": 1, "session": "paw-my-project", "branch": "feat/x",
 "worktree_path": "/path/to/my-project-feat-x", "worktree_kept": false}
```

`worktree_kept` is `true` when `--keep-worktree` left the worktree on disk.

### `git paw list-clis --json`

```json
{"schema_version": 1,
 "clis": [{"name": "my-agent", "display_name": "My Agent", "source": "custom",
   "path": "/usr/local/bin/my-agent"}]}
```

`source` is `detected` or `custom`. With no CLI found, `clis` is `[]`.

### `git paw config check --json`

```json
{"schema_version": 1,
 "files": [{"path": "/home/me/.config/git-paw/config.toml", "kind": "global",
   "present": false, "config_version": null},
  {"path": "/path/to/repo/.git-paw/config.toml", "kind": "repo",
   "present": true, "config_version": 1}],
 "findings": [{"file": "/path/to/repo/.git-paw/config.toml", "key_path": "broker.prot",
   "severity": "warning", "message": "unknown key `broker.prot` is ignored",
   "remedy": "remove the key, correct its spelling, or upgrade git-paw if it belongs to a newer version"}]}
```

`files` lists every config file considered, global first; `kind` is `global`
or `repo`. `config_version` is the version the config migration reads from the
file (`1` when it declares none), and `null` when the file is absent, is not
TOML, or declares an invalid version. Each finding's `key_path` is the dotted key it
concerns — for a type error, the key whose value is wrong (`broker.port` for
`port = "high"`) — and `null` only when no key can be named, as for a TOML
syntax error. `severity` is `error` or `warning`.

### `git paw finish --json`

```json
{"schema_version": 1, "target": "main", "target_created": false,
 "strategy": "ff-only", "broker_notified": true,
 "branches": [{"branch": "feat/x", "outcome": "integrated", "reason": null,
   "target_tip": "4f1c2a9e0b7d3c5a8e6f1b2d4c7a9e0f3b5d8c1a",
   "worktree_removed": true, "branch_deleted": true}],
 "directives": [], "error": null}
```

`target_created` is `true` when finish created the target. `strategy` is
`ff-only` or `merge-commit`. `broker_notified` is `true` when an
`agent.advanced-main` was published. `branches` holds one entry per processed
branch, in processing order: `outcome` is `integrated`,
`integrated_after_rebase`, `already_integrated` or `refused` (a branch the
queue skipped); `reason` says why for `refused` and is `null` otherwise;
`target_tip` is the target's full SHA after the branch was processed.
`directives` lists each rebase directive a queue published (or, without a
broker, printed), with its `branch` and `message`. `error` is `null`, or the
message of the error that stopped the queue. A refusal (exit 3) still prints
the document, with that branch's `outcome` `refused`; an error (exit 1) prints
it when at least one branch was processed; every other failure leaves stdout
empty.

### `git paw replay --json`

```json
{"schema_version": 1, "record": "paw-my-project-20261018T100000Z",
 "session": "paw-my-project", "started_at": "2026-10-18T10:00:00Z",
 "entries": [
  {"at": "2026-10-18T10:00:00Z", "agent": null, "source": "session",
   "kind": "started", "summary": "session paw-my-project started", "repeat": 1},
  {"at": "2026-10-18T10:00:02Z", "agent": "feat-x", "source": "broker",
   "kind": "status", "summary": "working", "repeat": 3},
  {"at": "2026-10-18T10:00:03.112Z", "agent": "feat-x", "source": "transcript",
   "kind": "tool", "summary": "Bash: cargo test", "repeat": 1},
  {"at": "2026-10-18T10:00:07Z", "agent": "feat-x", "source": "commit",
   "kind": "commit", "summary": "4f1c2a9 add login form", "repeat": 1}],
 "notes": ["feat/y: CLI 'codex' has no transcript source"]}
```

The same timeline as the text output, entry for entry. `at` and `started_at`
are RFC 3339 in UTC. `agent` is the agent id, `null` for a session-level entry.
`source` is `session`, `broker`, `commit` or `transcript`; `kind` is the entry's
label (`started`, `ended`, `attached`, `detached`, a broker message type such as
`status`, `commit`, `prompt`, `message` or `tool`). `summary` is sanitized as in
text mode. `repeat` is how many identical status heartbeats the entry stands
for. `notes` says why a source contributed nothing; in JSON mode notes appear
only here, never on stderr. `--raw` cannot be combined with `--json`.

### `git paw replay --list --json`

```json
{"schema_version": 1,
 "records": [{"name": "paw-my-project-20261018T100000Z", "session": "paw-my-project",
   "started_at": "2026-10-18T10:00:00Z", "legacy": false,
   "sources": {"manifest": true, "events": true, "terminal_capture": true},
   "agents": [{"agent_id": "feat-x", "branch": "feat/x", "cli": "claude"}]}]}
```

`records` lists the session records newest first; with none it is `[]`. A
`legacy` record has no manifest: its `agents` come from its capture files and
their `cli` is `null`.

## Deprecations

Every deprecated spelling git-paw still accepts, from the deprecation registry
the warnings themselves are printed from. Using one prints a single warning
line on stderr per item (per file, for a configuration key family) and process;
it never changes stdout or the exit code. An output field is published here
only — it is never warned about. "Read through migration" means a version-1
configuration file keeps loading for the life of config version 2: see
[Migrating from `[supervisor]`](configuration/README.md#migrating-from-supervisor).

| Item | Kind | Deprecated in | Use instead | Removed in |
|---|---|---|---|---|
| `supervisor` (broker root identity) | wire value | 0.21.0 | `orchestrator` | 1.0.0 |
| `supervisor.verify-now` (broker message type) | wire value | 0.21.0 | `orchestrator.verify-now` | 1.0.0 |
| `supervisor` (skill name) | skill name | 0.21.0 | `orchestrator` | 1.0.0 |
| `supervisor/` (skill override directory) | skill name | 0.21.0 | `orchestrator/` | 1.0.0 |
| `mode` (get_session_status output field) | output field | 0.21.0 | `session_mode` | 1.0.0 |
| `--supervisor` | flag | 0.21.0 | `--coordinated` | 1.0.0 |
| `--no-supervisor` | flag | 0.21.0 | `--bare` | 1.0.0 |
| `"auto"` (version-1 approval value) | configuration value | 0.21.0 | `"accept-edits"` | read through migration |
| `[supervisor] enabled` | configuration key | 0.21.0 | `default_mode` | read through migration |
| `[supervisor] cli` | configuration key | 0.21.0 | `[orchestrator] cli` | read through migration |
| `[supervisor] approval` | configuration key | 0.21.0 | `[orchestrator] approval` | read through migration |
| `[supervisor] verify_on_commit_nudge` | configuration key | 0.21.0 | `[orchestrator] verify_on_commit_nudge` | read through migration |
| `[supervisor] auto_revert` | configuration key | 0.21.0 | `[orchestrator] auto_revert` | read through migration |
| `[supervisor.escalation]` | configuration key | 0.21.0 | `[orchestrator.escalation]` | read through migration |
| `[supervisor] test_command` | configuration key | 0.21.0 | `[orchestrator.gates] test_command` | read through migration |
| `[supervisor] lint_command` | configuration key | 0.21.0 | `[orchestrator.gates] lint_command` | read through migration |
| `[supervisor] build_command` | configuration key | 0.21.0 | `[orchestrator.gates] build_command` | read through migration |
| `[supervisor] doc_build_command` | configuration key | 0.21.0 | `[orchestrator.gates] doc_build_command` | read through migration |
| `[supervisor] doc_tool_command` | configuration key | 0.21.0 | `[orchestrator.gates] doc_tool_command` | read through migration |
| `[supervisor] spec_validate_command` | configuration key | 0.21.0 | `[orchestrator.gates] spec_validate_command` | read through migration |
| `[supervisor] fmt_check_command` | configuration key | 0.21.0 | `[orchestrator.gates] fmt_check_command` | read through migration |
| `[supervisor] security_audit_command` | configuration key | 0.21.0 | `[orchestrator.gates] security_audit_command` | read through migration |
| `[supervisor] agent_approval` | configuration key | 0.21.0 | `[workers] approval` | read through migration |
| `[supervisor] strict_branch_guard` | configuration key | 0.21.0 | `[workers] strict_branch_guard` | read through migration |
| `[supervisor.tell]` | configuration key | 0.21.0 | `[workers.tell]` | read through migration |
| `[supervisor.auto_approve]` | configuration key | 0.17.0 | no effect | read through migration |
| `[supervisor.common_dev_allowlist]` | configuration key | 0.17.0 | no effect | read through migration |
| `[supervisor.correction]` | configuration key | 0.21.0 | `[drive.correction]` | read through migration |
| `[supervisor.conflict]` | configuration key | 0.21.0 | `[drive.conflict]` | read through migration |
| `[supervisor] learnings` | configuration key | 0.21.0 | `[drive.learnings] enabled` | read through migration |
| `[supervisor.learnings_config] flush_interval_seconds` | configuration key | 0.21.0 | `[drive.learnings] flush_interval_seconds` | read through migration |
| `[supervisor.learnings_config] broker_publish` | configuration key | 0.21.0 | `[drive.learnings] broker_publish` | read through migration |
| `[supervisor] manual_approvals_log` | configuration key | 0.21.0 | `[drive] manual_approvals_log` | read through migration |
| `[supervisor] branch_refresh` | configuration key | 0.21.0 | `[drive] branch_refresh` | read through migration |
| `[supervisor] no_progress_window_seconds` | configuration key | 0.21.0 | `[drive] no_progress_window_seconds` | read through migration |
| `[supervisor] context_bloat_threshold_k` | configuration key | 0.21.0 | `[drive] context_bloat_threshold_k` | read through migration |
| `[supervisor] budget_max_tokens` | configuration key | 0.21.0 | `[drive] budget_max_tokens` | read through migration |
| `[supervisor] budget_max_cost` | configuration key | 0.21.0 | `[drive] budget_max_cost` | read through migration |
| `[supervisor] budget_on_exhausted` | configuration key | 0.21.0 | `[drive] budget_on_exhausted` | read through migration |
| `[supervisor] blocked_on_supervisor_window_seconds` | configuration key | 0.21.0 | `[drive] blocked_on_orchestrator_window_seconds` | read through migration |

`git paw config check` lists every deprecated configuration key in a file, with
its replacement; [`git paw config migrate`](#git-paw-config-migrate) rewrites a
version-1 file with the replacements.

## Exit Codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | Error (git, tmux, config, or other failure) |
| 2 | Not attempted: the user cancelled (Ctrl+C or empty selection), or a check refused before anything changed, such as `start --from-specs` with uncommitted specs |
| 3 | `git paw finish` refused the integration under its merge policy; nothing changed |

## Internal subcommands

git-paw also has hidden subcommands that it runs itself; they are not listed in
`git paw --help` and are not meant to be invoked by hand:

- `__broker --session <name> --log-path <path>` — hosts a session's broker in
  its detached `broker` tmux window. `start`, recovery and resume launch it;
  `pause` closes its window and `stop` ends it with the session.
- `__dashboard` — renders the dashboard in pane 0 as a thin client of that
  broker.
- `__prompt-profile` — prints one resolved prompt-shape profile field for the
  bundled `sweep.sh` helper, or with `--all` every field as one
  `<field>=<value>` line each.
- `__pane (--agent <id> | --pane <n>)` — resolves an agent id to the pane its
  worktree owns, or a pane index to the agent that owns it, for `sweep.sh`'s
  `approve`, `capture` and `tell`. Prints `<agent_id> <pane_index> <cli>`, or
  `refused: <reason>` with exit `3`.
- `__send --agent <id>` — the backend of `sweep.sh tell`: reads a message on
  stdin, types it into that coding agent with verified submission, prints
  `delivered`, `wedged` or `refused: <reason>` and exits `0`, `2` or `3`.
