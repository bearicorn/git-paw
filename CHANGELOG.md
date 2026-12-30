# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.24.0] - 2026-12-30

git-paw is rebuilt around landing the branches agents built. It no longer starts or drives AI
CLIs: v0.23.0's tmux layer was most of the code and most of the upkeep, and every major harness
now starts agents in worktrees by itself. Agents come back, vendor-neutral, in v0.25.0; stay on
v0.23.0 until then if you rely on git-paw to start them (`brew pin git-paw`). See
[why git-paw changed](https://github.com/bearicorn/git-paw#why-git-paw-changed) and
[Moving from v0.23.0](https://bearicorn.github.io/git-paw/user-guide/migration.html), which says what
replaces each removed part and what became of each config key.

### Features

- *(land)* `git paw land` forecasts collisions with `git merge-tree`, orders branches (named, or
  clean first, a child after its parent), rebases each onto its target, runs the gate once on the
  rebased commit, and fast-forwards the target (local mode) or pushes and opens one request per
  branch (host mode). A conflict, failed gate or signal puts the branch back on its old tip, and a
  failed gate keeps the rebased commit under `refs/paw/held/<branch>`; a branch someone worked on
  meanwhile is never reset. Run again later, it records merged requests and restacks children with a lease, even
  after a squash merge, and never overwrites commits on the remote that the local branch lacks.
  Conflicts made only of `tasks.md` checkbox ticks keep every tick. `--dry-run` shows the plan with
  each branch's old tip and changes nothing; a bare `land` leaves out branches and requests that
  aren't yours until you name them
- *(land)* The plan lists the commits each branch brings. When git's log and git-paw's notes don't show
  that all of them were made on that branch, `land` asks at a terminal, and otherwise leaves the branch
  out and prints the `--base <commit>` commands to choose from; host mode says so in the plan. Work
  copied in as files, as `git merge --squash` does, leaves no trace and counts as the branch's own
- *(verify)* `git paw verify` runs named checks where `land` would, runs every gate check after a
  failure, keeps results per commit, stops a check past its time limit with its process group,
  and reports `base broken` when the target fails the same check
- *(provision)* `git paw provision` sets up a worktree: env files copied, shared folders linked, a
  port slot and `on_create` values in a managed `.env.local` block, optional guards against
  pushes and foreign-branch commits; the path is printed last. `--from <branch>` stacks
  a new branch on another one. Many can run at once
- *(status)* `git paw status` and bare `git paw` list held branches first, each branch's gate,
  request and next command; `git paw status <branch>` shows a hold's steps, the prompt for its agent
  and each check's last result and output
- *(clean)* `git paw clean` removes worktrees of landed branches, the branches git-paw created and,
  in host mode, the remote copies it pushed. It prints the command that brings a deleted branch back,
  good for `[land] keep_deleted_days` (30), and keeps a branch that has only landed on, say, `staging`
  unless `[land] keep_until_target = false`; saved check output goes after 30 days
- *(doctor)* `git paw doctor` checks git, every config layer, configured commands, the host login,
  the worktree folder and git-paw's records; `--fix` repairs git-paw's own and clears what
  v0.23.0 left (session records, hook blocks, marker and helper files, `AGENTS.md` sections and
  `.gitignore` lines), taking its worktrees over and printing the session ids it recorded, so you can
  resume by hand
- *(config)* Config version 3 (`[branches.*]`, `[worktree]`, `[verify]`, `[land]`, `[guards]`),
  read in three layers with provenance; every command an argument list run without a shell;
  `host = "github"` and `"gitlab"` presets; `git paw config check` names the key you meant, and says
  what became of a v0.23.0 key
- *(init)* `git paw init` writes a commented version 3 file (with `--local`, this clone's local
  file) and keeps a version 2 file, and v0.23.0's user-level one, as `config.v2.toml` with a
  carry-over list
- *(cli)* Every command that reports takes `--json` (`schema_version: 1`); exit codes are `0` done, `1` error,
  `2` nothing attempted, `3` stopped short, `129`/`130`/`143` for a `land` or `verify` stopped by a signal;
  `git paw help agents` is the page an agent session reads

### Removed

- **BREAKING** tmux sessions and everything that drove them: `start`, `stop`, `pause`, `attach`,
  `add`, `remove`, `purge`, `forget`, `finish`, `delegate`, `replay`, `approvals`, `mcp`,
  `setup-cli`, `list-clis`, `add-cli`, `remove-cli`, `selftest`, the helper commands agents
  called, `config migrate` and `doctor --live`. Each prints the command that replaces it and exits 2
- **BREAKING** The broker, the dashboard, the MCP server, CLI families and screen reading, agent
  profiles, spec providers, skills and `AGENTS.md` injection, and the deprecation registry
- **BREAKING** Config version 2 is refused with the steps to move; nothing migrates it
  automatically. State moves out of the repository to `$XDG_STATE_HOME/git-paw/`
- **BREAKING** git 2.38 or newer is required

## [0.23.0] - 2026-12-10

### Features

- *(config)* `git paw config migrate` rewrites a version-1 config file in the version-2 layout: each `[supervisor]` key moves to `default_mode`, `[orchestrator]`, `[orchestrator.gates]`, `[workers]` or `[drive]`, the deprecated auto-approval tables are dropped, `"auto"` is written as `"accept-edits"`, the implied `[dashboard] enabled = true` is written and `version = 2` is set. The file keeps its comments and layout and loads to the same configuration. `--dry-run` prints the diff and writes nothing; `--path` migrates another file, such as the user-level config. `git paw init`, `git paw config check` and `git paw doctor` now point at it for a version-1 file — see [Upgrading a version-1 file](https://bearicorn.github.io/git-paw/configuration/index.html#upgrading-a-version-1-file)
- *(specs)* Spec Kit worker prompts name every parallel neighbour: the phase worker lists the phase's `[P]` tasks and must not build what they own, and each `[P]` prompt names the phase worker, so parallel workers stop duplicating each other's work
- *(cli)* A per-CLI support matrix: each roster CLI has a support tier and verified version, `git paw doctor` reports them, recorded prompt shapes replay offline in CI, and `git paw doctor --live --cli <name>` checks an installed CLI end to end — see [Supported CLIs](https://bearicorn.github.io/git-paw/supported-clis.html). Only Claude is audited so far; the other CLIs follow in 0.24
- *(supervisor)* The unattended drive loop no longer exits on its heartbeat: after about 25 minutes without progress it publishes a `[drive] heartbeat:` question from `orchestrator` on the broker, naming each unmerged agent with its phase and tip and each unanswered verify-now, and keeps driving. Every exit is announced with a `[drive] loop exited: <outcome>` question before the summary, and `SIGINT`, `SIGTERM` or `SIGHUP` ends the loop through its summary with the new outcome `interrupted` (exit status 1), releasing its binding so a re-run binds at once **BREAKING**: `git paw start --unattended` no longer returns after an idle interval and the `heartbeat` outcome is gone; a script that relied on that exit must stop the loop with `SIGTERM` — see [Unattended mode](https://bearicorn.github.io/git-paw/user-guide/supervisor.html#unattended-mode---unattended)
- *(doctor)* A `clis.worker-user-settings` check warns when `CLAUDE_CONFIG_DIR` names a worker config folder whose `settings.json` claude-family workers will not read, because they launch with `--setting-sources project,local`; the remedy is a `[clis.<name>]` wrapper entry with `inherit_operator_config = true` — see [Customising Workers](https://bearicorn.github.io/git-paw/user-guide/customising-workers.html#when-doctor-flags-a-worker-folder)
- *(session)* `git paw forget` drops a stopped session's record once it lists no agents, without touching worktrees or branches, so an agent can end a session with `git paw stop`, `git paw remove <branch>` for each agent and `git paw forget` instead of `purge`. It refuses a running session or one that still records agents — see [`git paw forget`](https://bearicorn.github.io/git-paw/cli-reference.html#git-paw-forget)
- *(sweep)* `sweep.sh feedback-gate --tell` publishes feedback and types the same text into the worker's pane; when typing reports `delivered`, it records the seq at the broker's new `POST /pane-delivered` endpoint (authority credential required). A commit after that raises no `[delivery]` question for it, `GET /status` lists such seqs as `pane_delivered` apart from `unread`, and `sweep.sh delivery` prints `delivered (pane)`. A plain `sweep.sh tell` records nothing. The orchestrator skill now types feedback with `feedback-gate --tell` — see [Typing feedback into a worker](https://bearicorn.github.io/git-paw/user-guide/supervisor.html#typing-feedback-into-a-worker--feedback-gate---tell)

### Bug Fixes

- *(finish)* `git paw finish --rebase` no longer skips a branch for a shared `tasks.md` when each side only ticked boxes in it: the file is merged as the union of both sides' ticks, including ticks on adjacent lines that git reports as a conflict, and the branch is re-tested as before. Any other change to the file, `CHANGELOG.md` and lockfiles still skip the branch — see [finish](https://bearicorn.github.io/git-paw/cli-reference.html#git-paw-finish)
- *(boot)* Workers are told to publish `done` once after their final commit, code changes included: both boot-block forms and the coordination skill now agree, where the boot block used to say code-change tasks publish nothing. The MCP form of the boot block is used only when the worker's launch attaches git-paw's MCP server, which no launch does yet, so `family = "claude"` and `mcp = true` workers now get the `broker.sh` form; when the MCP form is used, each event names its `broker.sh` fallback — see [MCP tool form](https://bearicorn.github.io/git-paw/user-guide/coordination.html#mcp-tool-form)
- *(supervisor)* The `--unattended` drive loop nudges a worker that is committed, clean and idle with an unchanged tip for `[drive] committed_idle_seconds` (default 300, `0` off) to publish `done` if it is finished, and records one `committed-idle` escalation per commit; it never publishes `done` for the worker — see [Drive](https://bearicorn.github.io/git-paw/configuration/index.html#drive)
- *(sweep)* `sweep.sh detect-stuck` no longer flags a finished worker as `no-progress`: a worker at `done` or `verified` prints `not-stuck: <agent> (finished)`, and a committed worker idle at its input box is published once as `finished-idle`, keeping its `committed` status. A repeated detection prints nothing (`--verbose` shows it on stderr), and progress snapshots of agents from earlier sessions are dropped

### Testing

- The doctor, finish and single-command end-to-end checks run as unit tests; a CI test checks every suite run uses cargo nextest; the remove-pause lock test no longer races and leaves the flake register

### Miscellaneous

- *(deps)* Update pin-project-lite to 0.2.19 (0.2.17 was yanked)

## [0.22.0] - 2026-12-08

### Security

- *(deps)* Update serde_json to 1.0.157 for RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659: unvalidated `RawValue`, stack overflow on deeply nested untrusted input, and a non-UTF-8 error message

### Features

- *(logging)* Every run of a session keeps its own session record under `.git-paw/logs/<session>-<started>/`, with a manifest, each coding agent's terminal output and, with the broker on, the broker's `events.jsonl`; `git paw add` and recovery are captured too. Records are owner-only and never written through a symbolic link. `[logging] capture_terminal = false` keeps the manifest and events but skips terminal output, and `[logging] retain_sessions` keeps only the newest records. Records from earlier releases (`.git-paw/logs/<session>/`) stay readable with `--raw` — see [Session Logging](https://bearicorn.github.io/git-paw/user-guide/session-logging.html)
- *(replay)* `git paw replay` prints a session's timeline, built from its record, the broker's events, the commits and the agents' transcripts; `--json` gives the timeline and the record listing as documents **BREAKING**: `--color` and the stripped default output are removed; `git paw replay <branch> --raw | less -R` shows what `--color` showed — see [Replaying a Session](https://bearicorn.github.io/git-paw/user-guide/session-logging.html#replaying-a-session)
- *(replay)* Each agent's terminal is recorded as a timed asciinema cast, continued across recovery; `git paw replay <branch> --cast` plays it back with asciinema, and names the file when asciinema is not installed — see [Animated replay](https://bearicorn.github.io/git-paw/user-guide/session-logging.html#animated-replay)
- *(sweep)* `sweep.sh advanced-main` takes `--sha <sha>`, and the orchestrator skill passes the tip `git paw finish` reported, so the check works after finish has deleted the branch

### Bug Fixes

- *(start)* `git paw start --unattended` with a selection replaces a stopped session that has no agents, as its help says, instead of dropping the selection and starting with no agents; an unattended start that keeps a session names each selection it does not apply
- *(skills)* The unattended section of `AGENTS.local.md` shows the helper paths instead of `{{SWEEP_HELPER}}`

### Documentation

- *(doctor)* After an upgrade, the operator runs `git paw setup-cli claude --allowlist --yes`; an agent's own permission checks refuse to edit its settings file

### Testing

- `just test`, `just verify` and CI run the suite with `cargo nextest`, every test side by side, with doctests in a separate step: `just verify` went from about 84 min to about 12 min. CI runs the suite once on Linux (the coverage job) and once on macOS
- End-to-end tests that unit tests already cover moved to unit tests or were dropped, so fewer tests drive a real tmux session

## [0.21.0] - 2026-12-01

### Security

- *(setup-cli)* The Claude allowlist also denies edits to the main checkout's helpers by absolute path (`Edit(//<main-checkout>/.git-paw/skills/**)`, the same for `scripts`): the relative rules resolve against each session's working directory, so a worker in auto mode could rewrite the orchestrator's helper scripts by absolute path without a prompt. `git paw doctor` reports an allowlist applied without these rules (or for a checkout that has since moved) as out of date; re-run `git paw setup-cli claude --allowlist --yes` (after `git paw setup-cli claude --undo --yes` if doctor says the record holds entries this version no longer plans) — see [CLI setup](https://bearicorn.github.io/git-paw/user-guide/cli-setup.html#the-protection-rules)

### Features

- *(finish)* `git paw finish <branch>` integrates an agent's branch into a target branch and removes its worktree; it keeps late work and refuses rather than lose anything. `git paw finish` also takes a queue of branches, lands only the tested commit, and with `--rebase` rebases a branch the target cannot fast-forward to; a failed or interrupted run restores every branch it touched
- *(cli)* `git paw start --coordinated` and `--bare` name the two start modes, and the root identity is `orchestrator`; the old flags and names still work and warn through a deprecation registry
- *(config)* `git paw config check` validates the config files, naming the key in a type error; config files carry a schema `version` that `git paw init` writes and `git paw doctor` reports
- *(doctor,session)* `git paw doctor` compares the session file with what is running and `git paw doctor --fix` repairs it; every session write goes through a lock shared across processes, so concurrent commands no longer overwrite each other
- *(start)* After a resume, `git paw start` prints what each agent did since the session last ran (also over MCP)
- *(add)* `git paw add --dry-run` prints what the add would run without touching the session
- *(output)* Output honours `NO_COLOR`: piped and `NO_COLOR` output carry no escape sequences, and the dashboard stays readable without colour and in small terminals
- *(wire)* The session file, discovery file, approval records and broker messages each carry a `schema_version`, so later releases can read files and messages written by earlier ones
- *(config,worktree)* Share repo-local download caches across worktrees with `[worktree.shared_deps] links`: each listed gitignored directory becomes a symlink to the same directory in the main checkout, made before `on_create` and removed before a worktree is torn down. Build and install output (`target`, `node_modules`, `.venv`, `venv`), tracked or non-ignored paths, paths already in the worktree, an entry ignored only by a directory pattern (`entry/`, which does not match the link), and an entry reached through a symlink in the main checkout are refused with a warning — see [Runtime isolation](https://bearicorn.github.io/git-paw/user-guide/runtime-isolation.html#sharing-a-repo-local-download-cache)
- *(sweep)* `sweep.sh approve`, `capture` and `tell` take an agent id or a pane index; an id resolves to the pane the agent's worktree owns now, so it stays right after `git paw add` or `git paw remove` renumbers the panes — see [Addressing a worker](https://bearicorn.github.io/git-paw/user-guide/supervisor.html#addressing-a-worker--agent-id-or-pane-index)
- *(sweep)* `sweep.sh status` lists every roster agent: one the broker has not heard from yet shows as `not-seen` until its first publish
- *(cli)* Version every json document and replace tmux_running with terminal_alive **BREAKING**: `git paw status --json` no longer carries `tmux_running`; read `terminal_alive`, which carries the same value
- *(cli)* Add --json to add, remove and list-clis
- *(doctor,init,start)* Name one upgrade command and flag tracked generated files: doctor reports a repository set up by an older release with the remedy `git paw init` and lists generated files still tracked in the index with the `git rm -r --cached` command, which `init` and `start` print too — see [Upgrading git-paw](https://bearicorn.github.io/git-paw/user-guide/doctor.html#upgrading-git-paw)
- *(doctor,cli)* Check every configured CLI on this machine; an absent `default_spec_cli`, preset or profile CLI refuses before any worktree is created
- *(cli)* Resolve a relative `[clis.*].command` against the main working tree
- *(broker)* Give each repository its own default broker port **Behaviour change**: with no `[broker] port`, the broker no longer listens on 9119 but on a per-repository port in 9120–9919; pin `[broker] port = 9119` to keep the old address. A config saved by an older git-paw (which wrote `port = 9119`) stays pinned to 9119; delete that line to adopt the per-repository port
- *(specs)* Use `specs/` as Spec Kit's conventional directory, falling back to `.specify/specs` when only it exists
- *(session)* Recovery resumes a worker only when its conversation exists, otherwise relaunches it fresh under a new recorded session id, and falls back once when a resume exits **Behaviour change**: recovery now types into worker panes once they are ready — a short resume message to each resumed worker (`[workers] resume_message`, off with `[workers] resume_nudge = false`) and the launch prompt to each worker started fresh — see [Session lifecycle](https://bearicorn.github.io/git-paw/user-guide/session-lifecycle.html#resume-or-start-fresh)
- *(supervisor)* The `--unattended` drive loop detects a host sleep (`[drive] wake_gap_seconds`, default 120) and re-engages: relaunches exited workers, nudges idle ones, and escalates busy ones to the orchestrator without interrupting them
- *(config,agents)* Add the `accept-edits` approval level: it launches exactly what `auto` launched before (Claude `--permission-mode acceptEdits`, Codex `--sandbox workspace-write`). In a version-2 file `auto` now launches the CLI's own auto mode (Claude `--permission-mode auto`); an explicit version-1 `auto` (`agent_approval`, `[supervisor] approval`, a profile's `approval`, an `approval_args` key `auto`) loads as `accept-edits`, launches exactly as before, and warns once per file
- *(start,doctor)* `git paw start --dry-run` prints each worker's `approval:` level and flags, and `git paw doctor` gains an `approval levels` check listing what every level launches per CLI and who runs at it
- *(broker)* `agent.artifact` carries an optional `sha` naming the commit, and a finished rebase publishes one artifact with the new `rewritten` status (no verify nudge) from a new `post-rewrite` hook
- *(broker)* `DELETE /watch` withdraws a worktree: it stops its watcher and drops its agent from the conflict detector; it needs the session's authority credential, and `git paw remove` calls it before tearing the worktree down
- *(broker,helpers)* Explicit change-complete and frozen states: workers publish `agent.artifact { status: "done" }` once after their final commit, which draws a verify nudge with `trigger: "complete"` and the tip `sha` (per-commit nudges carry `trigger: "commit"`); `sweep.sh freeze <agent>` publishes the new `orchestrator.freeze` verdict and writes a `paw-frozen` marker that makes the worker's pre-commit hook refuse every commit until `agent.verified` or orchestrator `agent.feedback` (from `sweep.sh` or the MCP verdict tools) lifts it; `sweep.sh unfreeze` removes a stale marker and `git paw start` clears them when it launches, recovers or restarts a session — see [Agent Coordination](https://bearicorn.github.io/git-paw/user-guide/coordination.html#freeze)
- *(broker,supervisor)* Merge truth checked against SHAs: `agent.verified` carries the verified `sha` and `agent.advanced-main` the merged branch's `merged_sha`; a merged tip that is not the last verified one puts a `[merge-check]` question in the orchestrator inbox, and the `--unattended` exit summary counts a branch merged when its recorded merged tip is on the default branch, reporting later commits as `+N after merge`
- *(config,cli,session)* Make the agent grid configurable: `[layout] max_agents` (default 25) caps a session's agents, `[layout] agents_per_row` (default 5) sets panes per row, and `git paw start --max-agents <N>` overrides the cap for one launch; a session keeps the settings it was launched with for `add`, `remove` and recovery
- *(dashboard,cli,session)* The dashboard becomes an opt-in usage and event view: a usage panel with each worker's fresh input, cache-read, cache-write and output tokens and its cost when the CLI reports one (`unknown` with a reason otherwise), a subtotal per tier, a row for the drive loop's headless orchestrator invocations, a known-usage total with its cache-read share and progress against `budget_max_tokens` / `budget_max_cost`, next to the broker log, whose heartbeats now collapse per agent; `Tab` moves focus between the two panels. Turn it on with `[dashboard] enabled = true` or `git paw start --dashboard` (needs the broker). `git paw status` shows each agent's phase or status, its age and its pane, and `git paw status --json` gains `worktrees[].agent` and `orchestrator_usage` — see [Dashboard](https://bearicorn.github.io/git-paw/user-guide/dashboard.html)
- *(broker,helpers)* Delivery is visible: `POST /publish` answers `202 {"seq": N}`; the broker records each agent's read cursor (the highest `since` it polled its inbox with) and `/status` reports per agent `read_through` and its `unread` orchestrator messages; a commit made while orchestrator feedback or a freeze is unread puts one `[delivery]` question in the orchestrator inbox; `sweep.sh feedback-gate`, `verified`, `freeze`, `conflict-ack` and `answer` print `(seq N)`, and `sweep.sh delivery <agent> [<seq>]` answers `read` (exit 0) or `unread` (exit 1) — see [Agent Coordination](https://bearicorn.github.io/git-paw/user-guide/coordination.html#the-read-cursor--did-the-agent-read-it)
- *(broker)* A visibly busy agent keeps the wave from reading stalled: the broker host samples each agent's pane every 30 s, and a mid-response pane whose screen changed is activity — `/status` `wave` gains `last_activity_unix_secs` and `busy_agents`, `stalled` also needs no activity within the threshold, and `idle_seconds` is unchanged; a hung stream whose only change is its spinner and timer still stalls — see [Wave staleness](https://bearicorn.github.io/git-paw/user-guide/coordination.html#wave-staleness)

### Changed

- *(start,add)* `git paw start` and `git paw add` fail when a Claude worker at `auto` starts in another mode, as Claude Code does without notice when auto mode is unavailable to the account or model **Behaviour change**: start stops the session it created and add removes only the agent it added, with an `error:` line naming the worker, the mode it got and the `[workers] approval` setting to change; without a broker, start now waits for such a worker to be ready first, answering its first-run trust dialog as a broker launch does; the same check runs when `git paw start` recovers a stopped session, and a paused session's restart holds the prompt of a worker not in auto mode; a screen that shows no mode within the launch's 20-second wait (shared by all its workers) warns and continues
- *(sweep)* `sweep.sh` loads in about half a second instead of about five: it reads a CLI's prompt profile with one call, and the broker URL, drive tunables and test command only when a verb needs them
- *(start)* `git paw start --from-specs` / `--from-all-specs` / `--specs` refuses to launch when a selected spec has uncommitted changes **Behaviour change**: it used to print a warning in bare mode and check nothing in coordinated mode; it now exits 2 in both modes before creating any worktree, naming each spec and `--force`, which launches anyway with one warning. A script that launched from uncommitted specs must commit them or pass `--force`. Each spec is checked where its format keeps it, so an `OpenSpec` change is checked under `openspec/changes/<id>/`. A `--dry-run` preview never refuses: it warns and shows the plan. Specs kept outside the repository (`[specs] dir = "../shared-specs"`) are not checked. The MCP `start_session` tool has no `--force` override: commit the specs first
- *(specs)* Spec Kit `--from-all-specs` (and MCP `from_all_specs`) launches one feature per wave **Behaviour change**: it used to launch the current phase of every feature; it now launches only the first feature, in directory order, with an open task, and names every held feature on stderr. Set `[specs] wave = "all-features"` to keep the old behaviour. Tasks marked `[HUMAN]` are never given to a worker, and a `[P]` task that follows an open sequential task, or names another open task, joins the phase's consolidated worktree — see [Spec-Driven Launch](https://bearicorn.github.io/git-paw/user-guide/spec-driven-launch.html#spec-kit-format)
- *(specs)* Spec Kit branch names are capped at 48 characters after `task/` or `phase/` **Behaviour change**: long `[P]` branches get shorter names. A worktree created before the upgrade keeps its long branch; `finish` or `remove` it before relaunching that task
- *(supervisor)* A coordinated launch with the broker starts the broker before any worktree's `on_create` runs and prints `broker ready: <url>` on stderr once it answers, so an orchestrator that backgrounds `git paw start --unattended` knows when it can publish; a failed `on_create` takes the broker down with the session
- *(broker)* The shared `tasks.md` no longer raises forward or in-flight conflicts, as it already raised no ownership violation
- *(helpers)* `sweep.sh advanced-main` exits 2 without publishing when the merged branch's ref no longer resolves, and now sends the authority credential: the broker refuses an `agent.advanced-main` carrying `merged_sha` without it **Behaviour change**: an advanced-main for a branch already deleted must be published before the branch is removed
- *(supervisor)* An unattended run abandoned on a budget cap (`budget_on_exhausted = "abandon"`) reports `error: Budget: …` instead of `error: Session: …`; the exit status stays 1
- *(dashboard)* The dashboard is off by default and shows no agent roster **Behaviour change**: a version-2 config with `[broker] enabled = true` no longer gets a dashboard pane; the agents start at pane 0 and the grid uses the whole window. Set `[dashboard] enabled = true` (or pass `--dashboard`) to keep it. A version-1 config that enables the broker or has a `[dashboard]` table keeps its dashboard, and `git paw init`, `add-cli` and `remove-cli` write `[dashboard] enabled = true` into it when they stamp it as version 2. A running, paused or stopped session keeps the dashboard it was started with. For agent state, run `git paw status`
- *(dashboard)* A supervised session without the broker no longer opens a dashboard pane **Behaviour change**: a session started without `[broker] enabled = true` (for example from a version-1 config with `[supervisor] enabled = true` and no `[broker]` table) has no dashboard pane, and its agents start at pane 0; that pane only ever showed "broker unreachable". Enable the broker and the dashboard (`[dashboard] enabled = true` in a version-2 file, or `git paw start --dashboard`) to get it
- *(config)* Loading the configuration returns its warnings instead of printing them; each command prints them once through its output, and an in-process caller (the MCP server, a test) receives them instead of stderr
- *(config)* `auto` is now the default worker approval in every configuration version, and with no configuration file **Behaviour change**: upgrading users who never set an approval get Claude workers in Claude Code's auto mode (`--permission-mode auto`) instead of `acceptEdits`; an unset orchestrator approval follows it. Codex, `agy` and `qwen` launch the same flags as before. To keep the old behaviour set `[workers] approval = "accept-edits"`, or `[supervisor] agent_approval = "accept-edits"` in a version-1 file
- *(supervisor)* The default headless orchestrator one-shot now runs `claude --permission-mode auto -p` **Behaviour change**: with no `[orchestrator] approval` it inherits the new `auto` default, so Claude Code's auto mode, not a denied prompt, decides whether it may run a verdict verb (`sweep.sh verified`, `feedback-gate`, `conflict-ack`) or a merge; set `[orchestrator] approval = "accept-edits"` to keep it unable to sign off work

### Bug Fixes

- *(send)* `sweep.sh tell` reports `delivered` when the agent has started its turn, instead of `wedged` when the CLI reflows the echoed message or scrolls an earlier copy out of view
- *(prompt)* The permission-prompt detector, the launch-readiness dialog answerer and `sweep.sh` read the menu cursor glyph from the CLI's profile, so a `›` or overridden cursor is read correctly
- *(start)* A worktree left mid-rebase is reused wherever it is registered, including under the other `worktree_placement`, instead of failing to create a second worktree for the branch
- *(supervisor)* The budget-exhausted and cost-cap escalations say a budget cap stopped or cannot govern the run, instead of calling the agent stalled and asking for a pane review
- *(session,cli)* Recover a stale session on start and keep unconfirmed dirty worktrees **Behaviour change**: `git paw start` (every path, including `--unattended`) recovers a session whose tmux session is gone on its existing worktrees instead of purging it; `git paw purge --stale` skips a stale session with uncommitted changes, and `purge --stale --force` now purges it, uncommitted changes included; the `purge` preview lists worktrees with uncommitted changes
- *(supervisor)* End the drive loop when its tmux session is gone, stating the reason in the exit summary
- *(broker)* Conflict-detector messages carry their own sender **Behaviour change**: detector feedback now has `from: "conflict-detector"` and detector questions `agent_id: "conflict-detector"` instead of `orchestrator`; match the new id or the `[conflict-detector]` tag. `/publish` refuses that reserved id with `400`
- *(hooks)* Commits replayed by a rebase or `git am` no longer publish `committed` artifacts or verify nudges; the commit event lists exactly the commit's files without taking `index.lock`, and commits made with `GIT_PAW_ACTOR=orchestrator` (including git-paw's own rebases) publish nothing
- *(broker)* The watcher never takes a worktree's `index.lock` and stays silent while a rebase, merge, cherry-pick or revert is in progress
- *(broker)* An acknowledged conflict also stops repeat in-flight warnings and no longer ages out while the overlap is quiet
- *(hooks)* The commit hooks give up on the broker after 3 seconds instead of hanging `git commit` or `git rebase`, run under a user hook's `set -u`, and a merge commit concluded with `git commit` lists its changes against the first parent
- *(tmux)* Agent panes never inherit `GIT_PAW_ACTOR`, even when git-paw or the tmux server was started from a shell that exports it
- *(start)* Every failed coordinated start names its step on the `error:` line (broker start-up, provisioning a branch, pane attach, receipt write), and an interrupted start reports `error: interrupted`
- *(remove)* `git paw remove` refuses, before changing anything, to remove the agent whose pane is the last one in a running session's grid (no dashboard pane), since that closes the grid or ends the session; it names `git paw stop` and `git paw purge` instead. `git paw add` refuses a running session whose grid is already gone with an `error:` line instead of crashing

## [0.20.0] - 2026-11-13

### Features

- *(agents,config)* Keep worker safety on when a cli inherits the operator's config
- *(config,cli,supervisor)* Add worker and delegate agent profiles
- *(skills,supervisor)* Move the audit gates into orchestrator package references
- *(skills,agents)* Render per-cli coordination fragments for each agent's cli family
- *(skills,init,cli)* Install skill packages under .git-paw/skills and move helper grants to them
- *(agents)* Launch claude workers without prompt suggestions
- *(agents,config)* Launch claude-family workers without the operator's personal config

### Bug Fixes

- *(skills)* Resolve skill overrides from the repository, the user, then embedded

### Refactor

- *(skills)* Ship bundled skills as agentskills.io packages behind one registry

### Documentation

- *(specs)* Fold the v0.19.0 run findings into the v0.20.0 proposals
- *(specs)* Add the v0.20.0 change proposals

### Testing

- *(tmux)* Wait for the live-session fixture panes to run their command
## [0.19.0] - 2026-11-11

### Features

- *(agents,broker,session)* Route worker broker calls through broker.sh, scope the orchestrator pointer and refill emptied sessions **BREAKING**
- *(agents,supervisor,config)* Attribute worker usage and enforce an optional budget cap
- *(git,cli)* Never rebase over uncommitted work when a worktree is reused
- *(cli,supervisor,skills)* Verify every message typed to a coding agent
- *(cli,config,agents)* Declare worker sandboxes and keep native ones on at full-auto
- *(cli,config,supervisor)* Read each surface with its own cli prompt profile **BREAKING**
- *(config,agents)* Resolve each agent cli into a provider-family record and launch every worker from it **BREAKING**
- *(cli,worktree)* Add --no-rebase to add and never rebase over uncommitted work

### Bug Fixes

- *(supervisor,broker,mcp)* Refresh helpers on supervised launch and bound broker calls
- *(supervisor)* Report the native-sandbox refusal in a dry run
- *(specs,mcp)* Serve each spec format's own files from the mcp read tools **BREAKING**
- *(specs)* Stop pointing markdown workers at openspec/changes

### Refactor

- *(agents,supervisor,config)* Bring v0.19 in line with the architecture direction
- *(specs)* Require every per-format decision in each spec backend
- *(specs)* Make SpecBackend the strategy for every per-format decision

### Documentation

- *(supervisor,config)* Note when a supervised launch stops on the helper refresh and when helpers ignore GIT_PAW_BROKER_URL
- *(specs)* Propose architecture-conformance-fixes
- *(readme)* Rewrite the readme as a short landing page
- *(specs)* Propose worker-friction-fixes
- *(specs)* Propose four more v0.19.0 changes
- *(specs)* State ten header-only requirements in their bodies
- *(specs)* List the cli-provider capability in the specifications index
- *(specs)* State the session persistence requirement in its body
- *(specs)* Group the add rebase requirements and tidy the add hint and test comments
- *(specs)* Propose the first seven v0.19.0 changes

### CI/CD

- Build the aarch64-apple-darwin release on macos-15
- Ignore the rmcp advisory in cargo-audit as deny.toml already does
- Run the macos test job on macos-15
## [0.18.0] - 2026-10-29

### Features

- *(supervisor,config)* Hand unattended judgment calls to a headless orchestrator one-shot
- *(mcp,config)* Add consented spec-authoring tools confined to the change directory
- *(skills,init)* Export the orchestrator skill for driving a session from your own agent
- *(mcp)* Offer session lifecycle and verdict tools to a root session
- *(broker,session)* Require the session authority credential for verdicts **BREAKING**
- *(broker,dashboard)* Host the broker in its own process and make the dashboard a thin client
- *(supervisor,cli)* Re-attach a drive loop to a live session with start --unattended
- *(session,tmux,cli)* Lay out every pane-less session as the agent grid with hot-attach
- *(supervisor,session)* Move the orchestrator out of the session and drop the supervisor pane **BREAKING**
- *(skills)* Forbid git hook bypass, tmux driving and self-approval in the coordination skill
- *(broker,mcp,cli)* Add a cursor-based event read surface with wave staleness
- *(cli,config)* Judge applied cli setup against the settings file and report leftover grants
- *(cli)* Check that a spec workflow is reachable from a new worktree in git paw doctor

### Bug Fixes

- *(broker)* Treat a connection reset during the stale-broker probe as no live broker
- *(cli,session)* Submit the workflow entry point as its own line and name the worktree root
- *(tmux,session)* Split new grid rows full width so each agent's keystrokes reach its own pane
- *(supervisor)* Measure the unattended heartbeat from the last observed progress
- *(broker,mcp,skills)* Derive no publishing agent id in the main working tree

### Refactor

- *(cli)* Move the command bodies into the library as git_paw::commands
- *(supervisor)* Split the drive loop into pure decisions and an effect-applying shell
- *(tmux,supervisor,cli)* Reach terminal surfaces through a terminal backend port
- *(session,supervisor)* Resolve every surface role through a typed layout record

### Documentation

- *(specs)* Count window 0's panes now that the broker has its own window
- *(specs)* Spec the v0.18.0 orchestrator relocation changes

### Testing

- *(broker)* Wait for a freed test port to refuse connects before using it

### CI/CD

- Drop truncated profiles before merging coverage
## [0.17.0] - 2026-10-25

### Features

- *(cli)* Add git paw setup-cli to seed cli allow rules with consent
- *(supervisor)* Retire the auto-approve classifier **BREAKING**
- *(cli,config)* Launch a cli's configured command and detect cursor-agent **BREAKING**
- *(broker)* Guard the listener against browser and foreign-host requests **BREAKING**
- *(skills)* Teach read-tool and scratch-path discipline in the coordination skill
- *(session,cli)* Capture worker cli session ids and resume them on recovery

### Bug Fixes

- *(error,ci)* Remove non-test panics, lint-enforce the rule and run the binary's tests
- *(supervisor,session)* Wire governance docs and launch specs into the launch path
- *(init,session)* Provision bundled helpers on every launch path
- *(cli,tmux)* Report exited agent panes as stopped and identify panes by role
- *(broker)* Refuse a port held by another repository's broker
- *(broker)* Keep conflict escalation decisions across commits
- *(cli)* Stop never asks for confirmation; remove its --force flag **BREAKING**
- *(supervisor,cli)* Close the cli-unavailable detection gaps
- *(learnings)* Derive learning ids from a stable fnv-1a hash
- *(git,session)* Never delete a branch with unmerged commits on purge or remove
- *(skills,mcp)* Correct false claims in shipped boot blocks, prompts and messages
- *(mcp)* Accept the superpowers spec backend in startup validation
- *(supervisor)* Anchor the live-prompt gate on the modal block
- *(session)* Submit spec-driven boot prompts and gate every launch path on readiness
- *(supervisor)* Verify drive-loop nudges by input-box state
- *(skills)* Replace serde_yaml with a dependency-free frontmatter parser
- *(supervisor)* Derive the drive-loop exit summary from git refs

### Documentation

- *(agents)* Replay curated history with commit-tree in release-history-curation
- *(agents)* Add the target architecture guide and refresh stale docs
- *(user-guide)* Document that sandbox-exec refuses setuid binaries
- *(specs)* Spec the v0.17.0 reliability release changes

### Testing

- *(ci)* Isolate every session-touching test from the real session directory
## [0.16.0] - 2026-09-14

### Features

- *(config)* Add per-CLI prompt-shape profiles
- *(mcp)* Add an agent boot-event publish tool
- *(supervisor)* Refresh the integration branch before verification
- *(skills)* Export worker-guidance skills for permissions and worktree orientation
- *(cli)* Add attach subcommand and shell completions
- *(supervisor,session)* Harden unattended boot to first tool call

### Bug Fixes

- *(merge-loop)* Make drive-loop nudges submit reliably and stop at wind-down
- *(merge-loop)* Resolve the wave exit summary and bind the drive loop to its session
- *(session)* Scope purge --stale to the current repo
- *(session)* Honor default_spec_cli, resolve origin/HEAD, and reattach on start
- *(supervisor)* Stop seeding inert command allowlists into cli settings
- *(specs)* Point Spec Kit agents at their spec path in the boot prompt
- *(broker)* Exempt shared task-list edits from ownership-conflict detection
- *(user-guide)* Allow /private/tmp in the sandbox profile so heredocs work
- *(agents)* Stop leaking git-paw's own conventions into exported runtime prose
- *(merge-loop)* Stop instructing peers to cherry-pick each other's branches

### Refactor

- *(skills)* Move compiled export prose into assets

### Documentation

- *(agents)* Add the release-history-curation dev skill
- *(specs)* Spec v0.16.0 unattended-boot and friction-killers changes
## [0.15.0] - 2026-09-02

### Features

- *(doctor,user-guide)* FS-scoped sandbox workflow + security posture
- *(worktree,cli)* Per-worktree runtime isolation

### Documentation

- *(agents)* Link the remaining dev skills in AGENTS.md
## [0.14.0] - 2026-08-11

### Features

- *(supervisor)* Enforce one approver per pane with an exclusive claim
- *(cli,supervisor)* Single-source the classifier via a hidden __classify seam
- *(supervisor,approval)* Harden the unattended loop against four dogfood stalls
- *(dashboard,broker)* Status activity phrase and broker-log heartbeat dedup
- *(supervisor,tmux)* Fix supervisor top row at half the session height
- *(supervisor)* Autonomous orchestrator (pump-to-brain hand-off)
- *(init,config)* Backfill missing top-level config keys on init
- *(supervisor,config,broker)* Self-healing correction loop

### Bug Fixes

- *(session,error,tmux)* Pre-freeze code-quality closeout

### Refactor

- *(supervisor)* Model the worker lifecycle as a WorkerPhase enum
- *(dashboard)* Restructure the dashboard TUI as Model-View-Update
- *(git)* Route git.rs through the CommandRunner seam
- *(interactive)* Split interactive.rs into resolver/prompter/picker submodules
- *(init,broker,supervisor)* Source shared _paw_common.sh preamble from bundled helpers

### Documentation

- *(user-guide)* Add tiered-model workflow guide
## [0.13.0] - 2026-08-05

### Features

- *(broker)* Default absent no-contract list fields to empty vectors
- *(cli)* Give doctor a live session-lifecycle smoke arm
- *(cli)* Add git paw doctor read-only preflight diagnostics
- *(cli)* Hide selftest from the public command surface
- *(skills)* Add spec-organization dev skill for the Gate-3 spec audit
- *(detect,config)* Replace gemini cli with antigravity (agy)
- *(skills)* Add doc-completeness, security-review, safety-review, definition-of-done skills
- *(skills)* Add export-agnosticism agent skill across all export surfaces
- *(skills)* Consult the project's .agents/skills standards at author and review time
- *(skills)* Add code-standards agent skill (patterns, NFRs, do-not-touch)
- *(skills)* Add test-strategy agent skill and conformance guard

### Bug Fixes

- Lower the declared MSRV from 1.97 to 1.96
- *(broker)* Offload blocking publish work and recover a poisoned state lock
- *(dashboard,cli)* Shell-quote the binary path in the __dashboard command
- *(tmux,logging)* Shell-quote the pipe-pane log path
- *(tmux,session)* Sanitize the tmux session name at construction
- *(logging)* Attach pipe-pane on every launch path
- *(specs)* Reconcile the auto-approval live-prompt window contradiction
- *(specs)* Weave the agy-roster correction into merged cli-resolution

### Refactor

- *(tmux)* Route the runtime path through the CommandRunner seam
- *(cli)* Move supervisor mode into commands::supervisor (repoint source_audit)
- *(cli)* Extract the recover/start/add/remove handlers into src/commands
- *(cli)* Split main.rs handlers into src/commands modules
- *(git,tmux)* Add domain newtypes as the construction seam
- *(tmux)* Introduce CommandRunner seam at the builder execute site
- *(tmux)* Split tmux.rs into a tmux/ module tree (R1, behavior-preserving)
- *(config)* Split config.rs into a config/ module tree (R1, behavior-preserving)
- Code-analysis-refactor R1 idiom/hygiene (behavior-preserving)
- *(skills)* Merge security-review + safety-review into one security-and-safety-review skill

### Documentation

- *(user-guide)* Document git paw doctor and fold selftest under it
- *(specs)* Doctor checks for a python3 interpreter
- *(skills)* Capture the net-first consolidation doctrine in test-strategy
- *(skills)* Fold the namespacing doctrine into the spec-organization skill
- *(specs)* Spec-consolidation wave 6 — domain-grouped Specifications index
- *(specs)* Omit the deprecated --from-specs alias from the cli-interaction-e2e matrix

### Testing

- *(broker)* Make the H1 non-stall assertion deterministic on constrained CI
- *(broker)* Assert populated artifact payloads round-trip byte-equivalently
- *(cli)* Cover the doctor exit-code, --json and read-only contracts
- *(tmux)* Reap the isolated tmux server on TmuxTestEnv drop
- *(interactive)* Cover init migrate-supervisor prompt gating
- *(worktree)* Parse list-panes with a space delimiter
- *(cli)* Delete source-grep cli_specs_tty_proceeds_to_picker (behaviorally replaced)
- *(cli)* Add bare --specs spec-picker shown-gate (PTY)
- *(cli)* Add spec-launch dispatch rows to the cli-interaction-e2e matrix
- *(broker)* Trim raw-TCP per-code dups + table-ify delivery routing
- *(config)* Fold absent-section backward-compat fixtures into one table
- *(session)* Delete redundant session_integration.rs (unit tests fully cover it)
- *(config)* Table-ify default/section-absent/enum-parse clusters (safe wave)
- *(cli,supervisor)* Table-ify cli arg-parse + classifier clusters (safe wave)
- *(broker)* Table-ify messages.rs getter/slugify/payload clusters (safe wave)
- Consolidate error/layout/dashboard unit clusters into tables (safe wave)
- *(session)* Add session-logging capture-on-launch guard (net-first)
- *(cli)* Add CLI-resolution-chain guard (net-first)
- *(approval)* Add protected-path / out-of-worktree enforcement guard (net-first)
- *(specs)* Add superpowers backend integration guard (net-first)
- *(cli)* Fix clippy lints in prompt-matrix helpers
- *(interactive)* Add destructive-confirmation gating rows (stop, purge --force)
- *(interactive)* Add start-family PTY shown picker rows
- *(interactive)* Add start-family bypass rows to the prompt matrix
- *(interactive)* Promote shared PTY harness and add the init prompt-matrix slice
- *(skills)* Explicitly guard the standards-consult wording in the lang-agnostic audit

### CI/CD

- *(smoke)* Install python3 in the container smoke image
- *(container)* Run smoke-container as non-root + --init to mirror the CI runner

### Miscellaneous

- *(skills)* Rustfmt tests/standards_skill_consult.rs
## [0.12.0] - 2026-07-24

### Features

- *(specs)* Select the spec system from config/CLI only; remove filesystem auto-detection
- *(specs)* Add superpowers as a fourth spec backend
- *(supervisor)* Tier approval so the drive loop and supervisor act on disjoint sets

### Bug Fixes

- *(broker)* Monotonic poll cursor and duplicate-question suppression
- *(broker)* Accept any branch prefix in agent_id, not just feat ([#58](https://github.com/bearicorn/git-paw/pull/58))

### Documentation

- *(agents)* Enum-variant-ripple checklist (BrokerMessage + SpecBackendKind) and gate-exit-code note
- *(broker)* Update validate() rustdoc to the generalized agent_id regex

### CI/CD

- Scope caches to main and split coverage from the test matrix
## [0.11.0] - 2026-07-17

### Features

- *(supervisor)* Isolate operator memory via config-driven protected-path denial
- *(supervisor)* Supervisor-native approval mode decoupled from agent approval
- *(supervisor)* Seed per-worktree claude settings allowlists at attach and recovery
- *(supervisor)* Harden the approval send gate
- *(supervisor)* Source auto-approve whitelist from stack presets, add worktree dev-test rules
- *(broker,dashboard)* Add agent.answer message variant with targeted delivery (W15-11)
- *(broker)* Detect same-region edits via normalized cross-kind matching (W15-22a)

### Documentation

- *(user-guide)* Close doc-audit low-severity gaps in config, pause, and specs index
- *(skills)* De-opinionate exported verify/archive and spec-layout prose

### Testing

- *(e2e)* Use cat stand-in in add-remove e2e to avoid bare-shell boot-block dirt
- *(e2e)* Force remove_middle_agent past the bare-shell boot-block artifact

### CI/CD

- *(docs)* Split docs job into build-docs and deploy-docs
## [0.10.0] - 2026-07-13

### Features

- *(cli,init)* Provision bundled helpers into agent worktrees
- *(skills)* Bundle the on-demand docs-fetch skill and helper, gated on docs_base_url
- *(docs)* Generate agent-friendly discovery surface at build time
- *(init)* Document every config section in the generated init template

### Bug Fixes

- *(dashboard)* Exit on tty hang-up instead of trapping the input poll
- *(dashboard)* Harden orphan-exit against bind-failure and shell-reparent busy-loops
- *(dashboard)* Exit when orphaned and stop busy-redrawing while idle
- *(git,agents)* Harden the remove dirty-check against porcelain parse bleed

### Documentation

- *(specs)* Index every capability on the specifications page
- *(specs)* Backfill Purpose sections across archived capability specs
- Align docs with shipped behavior and add design principles

### Testing

- *(e2e)* Make broker-port-release checks TIME_WAIT-immune
- *(supervisor)* Assert approval-log rows track first/last-seen
- *(specs)* Guard against the archived Purpose placeholder

### CI/CD

- *(docs)* Add workflow_dispatch for on-demand pages redeploy
## [0.9.0] - 2026-07-06

### Features

- *(supervisor)* Add git paw start --unattended in-process drive loop
- *(supervisor)* Capture qualitative learnings via sweep.sh learn and the tooling_friction category
- *(supervisor)* Add a broker-mediated approval-send gate with live-prompt re-confirm
- *(broker)* Widen the sweep.sh helper surface for status-publish and by-path grants
- *(supervisor)* Detect stream-timeout, context-bloat, no-progress, and blocked stalls
- *(broker)* Classify in-flight overlaps as additive vs true conflicts
- *(cli)* Add git paw selftest subcommand with an isolated lifecycle harness
- *(supervisor)* Auto-approve classifier for safe permission prompts
- *(interactive)* Add fuzzy-filter multi-select branch and spec pickers

### Bug Fixes

- *(supervisor)* Run the five verification gates against the re-resolved branch tip
- *(skills)* De-opinionate commit-message format in the bundled coordination skill
- *(worktree)* Ignore git-paw-managed files in the remove dirty-check

### Documentation

- *(governance)* Add behavioral guidelines to AGENTS.md
- *(readme)* Refresh logo and banner assets, resize logo to 288px
## [0.8.0] - 2026-06-26

### Features

- *(agents)* Inject managed block into gitignored sidecar, not tracked AGENTS.md
- *(agent)* Bundle broker.sh helper; least-privilege boot allowlist
- *(dashboard)* Enlarge broker-log panel with configurable height
- *(orchestration)* Launch-readiness gate, remove-by-pane-id, equal-width rows
- *(supervisor)* Prefix-grant dev-allowlist + genericise DEV_ALLOWLIST_PRESET
- *(worktree)* Configurable worktree placement (child vs sibling)
- *(skills)* Add stand-by-after-commit + releasable-unit commit discipline
- *(dashboard)* Drop the always-blank Summary column from the agent table

### Bug Fixes

- *(init)* Gitignore .git-paw/session-learnings.md

### Documentation

- *(readme)* Add centered logo to the README header
- Add logo to README header ([#54](https://github.com/bearicorn/git-paw/pull/54))
## [0.7.0] - 2026-06-24

### Features

- *(mcp)* Add source-browsing tools (list_files, read_file, search_code)
- *(mcp)* Add read-only documentation tools (get_readme, list_docs, get_doc)
- *(mcp)* Add read-only MCP server (`git paw mcp`) over stdio
- *(learnings)* Disclose no-telemetry stance and opt-in sharing
- *(broker)* Live watch-target registration for hot-added agents

### Bug Fixes

- *(mcp)* Advertise git-paw server identity + configurable [mcp] name
## [0.6.0] - 2026-06-17

### Features

- *(ci)* Cold-start CI parity with containerised smoke recipes
- *(config,init)* CLI-agnostic boot, config-driven dev-allowlist, repo-local tmp scratch
- *(session,cli)* Git paw add/remove, session bugfixes, launch/recovery robustness
- *(supervisor,skills)* /tell routing, opsx role-gating, verification discipline, lang-agnostic skills
- *(dashboard,tmux)* Broker-log panel, supervisor introspection, pane affordances
- *(broker)* Advanced-main + learning message variants, region-level conflict detection, roster hygiene

### Documentation

- *(governance)* Document PR-based release flow
- V0.6.0 user guide, CLI reference, and configuration updates

### Testing

- Cover v0.6.0 capabilities (broker, dashboard, supervisor, session, init)
## [0.5.0] - 2026-05-25

### Features

- *(cli,main,interactive)* SpecMode dispatcher, pause subcommand, --no-supervisor, --specs picker, --from-specs --supervisor routing
- *(init,skills)* Bundle sweep.sh helper installed by git paw init, idempotent merge against existing configs
- *(supervisor)* Supervisor-as-pane, dev-allowlist seeding, default-config fallback, auto-approve, stall detection, layout helper
- *(tmux,git,agents,session,dirs)* Pause primitives, idempotent worktrees, AGENTS.md boot-block lifecycle, worktree base rebase
- *(dashboard)* Supervisor-as-pane row, prompt-inbox removal, phase-aware status, layout collapse
- *(config)* [governance], [common_dev_allowlist], supervisor gate-command keys, user_config_path override
- *(skills)* Supervisor + coordination skill v0.5.0 doctrine
- *(specs)* Spec Kit backend, backend-tagged SpecEntry, per-backend boot-prompt dispatch
- *(broker)* Agent.intent, learnings aggregator, conflict detector, status payload metadata, agent_id validation

### Bug Fixes

- *(tmux,test-isolation)* CI failures from -p vs -l N% split syntax and test-process env leakage
- *(tmux)* Pass -x/-y plus set default-size for headless tmux environments
- *(docs)* List all crates in third-party licenses page

### Documentation

- Align README, mdBook, AGENTS.md, and user-guide with v0.5.0 surface
- *(specs)* V0.5.0 OpenSpec changes, archive plan, and main-spec alignment

### Testing

- Behavioral coverage for v0.5.0 surfaces + tmux/config-integration isolation harness
## [0.4.0] - 2026-05-06

### Features

- *(supervisor)* Auto-approve patterns
- *(supervisor)* Mode with merge loop, session summary, recovery, question forwarding
- *(cli,config,init,git)* Supervisor + force flags, supervisor config schema, branch handling
- *(dashboard)* Committed counter, prompt-inbox interactivity, message log panel, layout
- *(broker)* Hook injection, watcher, sticky terminal status, real uptime, verified/feedback messages
- *(skills)* Standardize agent-skill resolution to agentskills.io layout
- *(detect)* Expand auto-detection to cover 10 additional AI CLI tools

### Documentation

- Align README, mdBook, and AGENTS.md with v0.4.0 surface
- *(specs)* V0.4.0 OpenSpec changes, archive plan, and main-spec alignment

### Testing

- Behavioral integration and unit tests for v0.4.0
## [0.3.0] - 2026-04-10

### Features

- *(broker)* Wire broker into session lifecycle and update docs ([#43](https://github.com/bearicorn/git-paw/pull/43))
- Add dashboard, skills, and agent coordination
- *(broker)* Add HTTP broker with message types, delivery, and config

### CI/CD

- *(deps)* Switch dependabot to monthly and ignore cargo-dist actions
- *(deps)* Bump actions/deploy-pages from 4 to 5 (#40) ([#40](https://github.com/bearicorn/git-paw/pull/40))

### Build

- *(deps)* Bump toml from 0.9.12+spec-1.1.0 to 1.1.2+spec-1.1.0 (#41) ([#41](https://github.com/bearicorn/git-paw/pull/41))
## [0.2.0] - 2026-04-08

### Features

- Add v0.2.0 spec-driven launch, init, logging, replay, and AGENTS.md integration ([#42](https://github.com/bearicorn/git-paw/pull/42))
## [0.1.0] - 2026-03-25

### Features

- Add CLI tool for parallel AI coding sessions across git worktrees
[0.23.0]: https://github.com/bearicorn/git-paw/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/bearicorn/git-paw/compare/v0.21.0...v0.22.0
[0.21.0]: https://github.com/bearicorn/git-paw/compare/v0.20.0...v0.21.0
[0.20.0]: https://github.com/bearicorn/git-paw/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/bearicorn/git-paw/compare/v0.18.0...v0.19.0
[0.18.0]: https://github.com/bearicorn/git-paw/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/bearicorn/git-paw/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/bearicorn/git-paw/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/bearicorn/git-paw/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/bearicorn/git-paw/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/bearicorn/git-paw/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/bearicorn/git-paw/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/bearicorn/git-paw/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/bearicorn/git-paw/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/bearicorn/git-paw/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/bearicorn/git-paw/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/bearicorn/git-paw/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/bearicorn/git-paw/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/bearicorn/git-paw/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/bearicorn/git-paw/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/bearicorn/git-paw/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/bearicorn/git-paw/compare/v0.1.0...v0.2.0

