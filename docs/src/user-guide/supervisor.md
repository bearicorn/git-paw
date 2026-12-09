# Coordinated mode

**Coordinated mode** is a git-paw session with the broker (and, opt-in, the
[dashboard](dashboard.md)) and broker boot prompts for every coding agent (the **workers**), driven by an
**orchestrator**: your own agent session, outside tmux, at the repository
root. A **bare** session has only worktrees and agent panes. Releases before
0.21.0 called coordinated mode "supervisor mode".

This chapter mirrors the user-facing prose for the bundled orchestrator
skill (`assets/agent-skills/orchestrator/SKILL.md`, exported to
`.git-paw/skills/orchestrator/SKILL.md`) — the doctrine the orchestrator runs
against in coordinated mode. Sections here document the same rules the skill
teaches, so users reading the mdBook can understand the orchestrator's
behaviour without opening the skill file directly.

For the launcher-level "how do I start coordinated mode" walkthrough, see
[Quick Start: Orchestrator Mode](../quick-start-orchestrator.md). For the
broker-side message contract the orchestrator exchanges with coding agents, see
[Agent Coordination](coordination.md).

## Starting in coordinated mode

`git paw start --coordinated` starts a coordinated session; `git paw start
--bare` starts a bare one. The two flags are mutually exclusive. git-paw picks
the start mode from the first rule that matches:

1. `--bare` → bare.
2. `--coordinated` or `--unattended` → coordinated.
3. `default_mode` in the config (`"coordinated"` or `"bare"`).
4. `--dry-run` → bare.
5. Otherwise git-paw asks "Start in coordinated mode?"; when stdin is not a
   terminal it starts bare without asking.

`git paw init` asks "Use coordinated mode by default?" and writes
`default_mode` (with `[orchestrator.gates] test_command` on yes):

```toml
default_mode = "coordinated"   # or "bare"
```

`--supervisor` and `--no-supervisor` still work as hidden aliases of
`--coordinated` and `--bare` until 1.0.0; each use prints one deprecation
warning on stderr. A version-1 config's `[supervisor] enabled = true` /
`false` is read as `default_mode = "coordinated"` / `"bare"`, and the other
`[supervisor]` keys as their version-2 keys in `[orchestrator]`,
`[orchestrator.gates]`, `[workers]` and `[drive]`, with one warning per key
family — see
[Migrating from `[supervisor]`](../configuration/README.md#migrating-from-supervisor).

The session's root identity on the broker is `orchestrator` (its inbox is
`/messages/orchestrator`; the old `supervisor` spelling is still accepted and
normalized). It is not an agent, so `git paw remove orchestrator` (or
`supervisor`) is refused with a pointer to `git paw stop`, which ends the
whole session. The MCP `get_session_status` tool reports the mode as
`session_mode` (`"coordinated"` or `"bare"`); its older `mode` field is
deprecated. `git paw doctor` reports the mode, the gate commands and the
`sweep.sh` helper in its **Coordination** group (check ids
`coordination.mode`, `coordination.gate-commands` or one
`coordination.gate-<name>` per configured gate, `coordination.sweep-sh` and
`coordination.budget-max-cost`). The bundled skill is named `orchestrator`;
asking for it as `supervisor` still works and warns.

## Which CLI the coding agents launch with

A coordinated launch given neither `--branches` nor a spec selection runs the
same interactive selection flow as `git paw start`: the branch picker, the
assignment-mode prompt, and the CLI picker (uniform, or one picker per branch).
Each coding agent then launches with **the CLI that selection mapped to its
branch** — the uniform choice, or that branch's own per-branch choice.
`default_cli` only pre-selects an entry in those pickers; it never skips them.

The session-wide fallback — `--cli`, else `default_cli`, else
`[orchestrator] cli` — applies only to launch paths that show no CLI picker,
such as `--branches` without `--cli`; when none of the three is set the
launch fails, naming `--cli` and `default_cli`. Spec-driven branches keep
their own resolution chain (see [Spec-driven launch](spec-driven-launch.md)).

## Session layout: the orchestrator runs outside the session

A coordinated session holds **one coding agent per pane**, row-major (at
most `[layout] agents_per_row` per row, five by default), from pane 0. With
the opt-in [dashboard](dashboard.md) (`git paw start --dashboard` or
`[dashboard] enabled = true`), the **dashboard is at pane 0** as a full-width
top row and the agents start at pane 1 below it. No pane runs an orchestrator CLI. The orchestrator is your
own agent session, run outside tmux at the repository root. The launch
re-renders the exported orchestrator skill
(`.git-paw/skills/orchestrator/SKILL.md`, with the gate commands and the
spec-path doctrine) and writes the session context — the session name, the
broker URL, the helper paths, any `[governance]` documents and, under
`--unattended`, the drive-loop directive — into the gitignored sidecar
`.git-paw/AGENTS.local.md`, and prints both paths with the attach hint. The
orchestrator reads them and drives the run through the bundled helpers
(`.git-paw/skills/orchestrator/scripts/sweep.sh`, `broker.sh`) or the MCP server. See
[Driving the session from your own agent](#driving-the-session-from-your-own-agent). Its
`orchestrator` row appears in the broker's `/status` once it publishes its own
`agent.status`; the launcher never publishes on its behalf.

`[orchestrator] cli` (else `default_cli`) names the orchestrator's CLI in that
context and is the coding agents' last CLI fallback; no orchestrator CLI is
needed to launch. It is also the CLI the `--unattended` drive loop runs
headlessly for a judgment call (see
[Headless hand-off](#headless-hand-off-of-judgment-calls)).
`[orchestrator] approval` shapes no pane command — it is the approval level of
those headless invocations.

A live session started by an earlier release (orchestrator CLI at pane 0,
dashboard at pane 1, agents from pane 2) keeps working until it ends: every
command derives the agent panes from the session's recorded dashboard index,
and nothing types into that session's first two panes. Recovering it rebuilds
the layout above.

## Driving the session from your own agent

The orchestrator is whatever agent session you already use — any agent CLI,
at the repository root, outside tmux. git-paw gives it three things:

| File | Written by | What it holds |
|---|---|---|
| `.git-paw/skills/orchestrator/SKILL.md` | `git paw init`, refreshed by `git paw start` | The orchestrator skill (the procedure: five gates, merge orchestration, stuck detection, routing), rendered with your `[orchestrator.gates]` gate commands and configured spec format. It carries no session value, so one file serves every session. The three audit gates live beside it in `references/gates/` (see [Audit-gate references and delegation](#audit-gate-references-and-delegation)). |
| `.git-paw/AGENTS.local.md` | `git paw start` | The **session context**: session name, broker URL, helper paths, the discovery file, `[governance]` documents, the drive-loop directive under `--unattended`, and a pointer to `SKILL.md`. The only file carrying this session's values. |
| `AGENTS.md` pointer section | `git paw init` | A short section between `<!-- git-paw-orchestrator:start -->` and `<!-- git-paw-orchestrator:end -->` telling the agent session at the repository root that, when a git-paw session is active, it is the orchestrator and should read the two files above. The section scopes itself to that root session: coding agents in worktrees, which check out the same tracked `AGENTS.md`, are told to ignore it. `git paw stop` and `git paw purge` leave it in place. See [AGENTS.md Injection](agents-md.md#orchestrator-pointer-section). |

Both `.git-paw/skills/` exports (the orchestrator skill and the `cli-setup`
skill beside it) are in the standard skill-directory layout, so a skill-aware
CLI can load them directly; copy or symlink them into a vendor skill directory
if your CLI needs that. Over MCP, `get_skill` serves the same skill under the
name `orchestrator` (the deprecated name `supervisor` still works and warns).

**The surfaces it uses.**

- **Follow the session** by blocking on the broker's event cursor — the MCP
  `wait_for_events` tool or `.git-paw/skills/orchestrator/scripts/sweep.sh events` — carrying the
  returned cursor forward, and inspect when an event or a `stalled` wave says
  to. `get_session_status`, `sweep.sh status` and `sweep.sh inbox` read the
  roster and the orchestrator's inbox. A sampled pane capture can miss a
  prompt that was answered and replaced between two samples, so capture
  (`sweep.sh capture <agent|pane>`) is for inspection, not detection.
- **Publish verdicts** only through the credential-carrying helpers:
  `sweep.sh verified`, `sweep.sh feedback-gate` and `sweep.sh conflict-ack`
  (in the root session, the MCP `publish_verified` and `publish_feedback` tools
  do the same). The broker refuses a verdict without the session's authority
  credential.
- **Answer and announce** with `sweep.sh answer <agent> <text> [re]` and, after
  each merge, `sweep.sh advanced-main <merged-branch> <summary>`. Its own
  questions and main-side intents go through
  `broker.sh --agent orchestrator question|intent`. The skill contains no raw
  HTTP request.
- **Run the session** from the root session with `git paw` commands or the MCP
  `start_session`, `pause_session`, `stop_session` and `purge_session` tools.

**Pairing with `--unattended`.** `git paw start --unattended` adds the
in-process drive loop: it keeps the panes moving and escalates every live
permission prompt to the broker, approving none. The orchestrator reads those
escalations first each cycle, relays each prompt to you in its own session, and
runs `sweep.sh approve <agent|pane>` only on your explicit instruction. It merges as
soon as every expected agent is verified and escalates only on a conflict, an
exhausted correction cycle or a regression (see
[Merge orchestration](#merge-orchestration)). The loop tells the orchestrator
two things on the broker, each as an `agent.question` from `orchestrator`: a
`[drive] heartbeat:` notice after about 25 minutes without progress, naming the
agents and verify-now nudges the wave is waiting on (act on them; no reply is
needed), and a `[drive] loop exited: <outcome>` notice when the loop stops. If
the outcome is not `completed` and the session is still live, re-run
`git paw start --unattended` to re-attach a drive loop to it. The driving session can itself be remote-controlled from a
phone — see [Remote Control](remote-control.md).

## Unattended mode (`--unattended`)

`git paw start --unattended` runs a coordinated wave to completion with **no
human in the seat**. Without it, `git paw start --coordinated` builds the tmux
session and returns immediately with an attach hint, expecting a human (or a
throwaway pane-scraper script) to watch the panes, answer permission prompts,
and notice when the work is done. `--unattended` folds the *driving* half of
that operator loop into the tool itself.

`--unattended` engages coordinated mode (you do not also need `--coordinated`),
then — instead of returning — runs an **in-process drive loop** in the
foreground `git paw start` process. It is designed for detached operation: it
does not attach a terminal and does not replace your shell with an interactive
orchestrator CLI. It is mutually exclusive with `--bare`.

**Knowing when the broker answers.** With the broker enabled, a coordinated
launch opens the session with its dashboard and starts the broker *before* any
worktree's `on_create` hook runs, then prints one line on stderr:

```
broker ready: http://127.0.0.1:<port>
```

Agents are registered with the broker as each one attaches, and their panes
join the grid once every worktree is provisioned, laid out exactly as before.
An orchestrator that runs `git paw start --unattended` in the background should
wait for that line before it publishes; from then on the broker accepts
publishes while the slower `on_create` hooks still run. `--unattended` against
a live, paused or stopped session prints the same line once the session's broker
answers. If a hook fails, or the launch is interrupted (Ctrl-C, SIGTERM, SIGHUP)
or panics before its session is recorded, it tears down the session and its
broker together, so the next `git paw start` is not blocked by a session nothing
can stop.

> **`--unattended` approves nothing.** The loop detects live permission prompts
> and escalates every one of them for a human decision; it never answers one.
> For a run that genuinely does not stop for prompts, the decision has to be
> made *before* the prompt exists — in your agent CLI's own allow rules, or by
> launching the agents at `[workers] approval = "full-auto"` inside the
> documented [sandbox](./sandbox.md). See [Agent permissions](#agent-permissions).

Each poll (~15 seconds) the loop:

- **Sweeps every coding-agent pane** — and only those. It enumerates panes and
  resolves each to its agent by `pane_current_path` (never by pane index,
  which drifts), capturing each coding pane with its own `capture-pane` call.
  The dashboard, and any pane no agent worktree owns, is never captured,
  escalated or typed into.
- **Acts only on a live prompt** — the prompt's structural markers (numbered
  option glyphs and/or the `Do you want to …` question, with the
  `Esc to cancel` footer) anchored on the modal block itself, searching
  upward from the end of the capture and tolerating up to 13 non-blank
  trailing lines of non-prompt content below it (a task list, a status strip,
  a progress footer), so a CLI that renders chrome under its input area
  doesn't hide a live modal — and so a prompt offering a "don't ask again"
  option is detected too. Beyond that true end, liveness requires the modal's
  actual shape (the footer anchoring a line, with an option list nearby), not
  a bare mention of the footer text in narration or tool output. Prompt-like
  text scrolled well past that bound is ignored.
- **Escalates every live prompt, whatever the command is.** The loop makes no
  judgement about the prompted command — `ls -la` and `rm -rf /` are handled
  identically. The prompt is recorded on the broker as an `agent.question`
  review item (from `orchestrator`), written to the
  [manual-decision log](#manual-approvals), captured as a learning, and listed
  in the exit summary. **No keystroke is sent**, to that pane or any other: the
  orchestrator outside the session reads the review item and relays it to the
  human.
- **Submits a directive left buffered on an idle pane.** A pane showing no
  live prompt and no mid-response marker, whose input box still holds
  unsubmitted text, has a stranded directive: the CLI swallowed the first
  `Enter` into its paste buffer. The loop sends a follow-up `Enter` first; if
  the text survives that, it runs the same clear-and-recover sequence nudges
  use (see below), re-typing the text read from the whole input box. A
  paste-buffer placeholder is never cleared — it is escalated instead. Neither
  the live-prompt scan (there is no prompt) nor the ~25-minute stuck detector
  would otherwise surface that stall. A pane that is actively generating is
  never touched.
- **Keeps the wave moving while a prompt waits.** An escalation is
  non-blocking: one agent parked on a prompt never freezes the others, and the
  loop does not wait for anyone to answer. Repeated escalations are
  deduplicated per `(agent, command-shape)` within a five-minute window, so a
  prompt still unanswered after that window is re-escalated as a reminder
  rather than every fifteen seconds. A prompt nobody ever answers does not, on
  its own, end the run — the wave ends on completion, and the heartbeat
  only notifies.
- **Leaves judgment calls on the broker** — see
  [The loop is a pump, the orchestrator is the brain](#the-loop-is-a-pump-the-orchestrator-is-the-brain)
  — and hands a question, a merge decision or a correction-exhausted branch to
  a [headless one-shot orchestrator](#headless-hand-off-of-judgment-calls)
  when one resolves.
- **Re-engages a gate-failed worker**, when
  [`[drive.correction] auto_loopback`](#unattended-correction-loop) is
  enabled — closing the verify↔fix cycle without a human hop.

The loop keeps polling until one of the exit conditions below. Separately, it
tells the orchestrator when the wave has gone quiet:

- **Heartbeat notice** — about 25 minutes pass **without progress**, so the
  loop publishes one `[drive] heartbeat:` question from `orchestrator` on the
  broker and **keeps driving**. The notice says how long the wave has been
  quiet and names each unmerged agent with its phase and branch tip, and each
  `orchestrator.verify-now` nudge that no `agent.verified`, `agent.feedback`
  or merge has answered yet. While the wave stays quiet it repeats once per
  interval. Progress is a coding agent's branch tip moving (a new commit) or
  its phase advancing (e.g. `working` → `committed` → `verified`/`done`); the
  interval is measured from the later of the last progress and the last
  notice, not from launch. Nothing the loop does itself counts — its
  escalations, its reminder re-escalations of an unanswered prompt, the
  learnings it records, its notices, its own rebases of a branch after a
  merge — and neither does changed pane output or a repeated `working`
  status. Before notifying, the loop takes one fresh status look, so a `done`
  published during a long tick ends the run as `completed` instead. A notice
  is not an escalation: it never changes the outcome, the summary's
  escalation list, the manual-decision log or the learnings, and a notice the
  broker refuses only prints a warning.

The exit conditions are:

1. **Completion** — a terminal PASS/FAIL verdict is signalled, or every agent's
   tasks are checked complete.
2. **Stuck / bloat** — the stuck-detection signal fires.
3. **Interrupted** — the process receives `SIGINT`, `SIGTERM` or `SIGHUP`.
   The loop stops at its next tick (within one poll interval), types nothing
   more, and exits through its summary with outcome `interrupted` and exit
   status 1, releasing its binding and leaving the session, agents and broker
   running. A second signal while it winds down ends the process at once. A
   loop killed with `SIGKILL` announces nothing; its binding lapses after the
   staleness window.
4. **Session torn down** — the loop's own session instance is purged, stopped,
   or replaced, its binding is revoked, or its tmux session is gone (see
   [Session-instance lifecycle](#session-instance-lifecycle) below).
5. **Budget exhausted** — with `[drive] budget_on_exhausted = "abandon"`,
   a breached `budget_max_tokens` or `budget_max_cost` cap ends the run with
   outcome `budget-exhausted` and exit status 1, printing
   `error: Budget: the unattended run ended on a budget cap (budget-exhausted); the agents are still running`
   and leaving every worker running (see [Usage and the budget guardrail](#usage-and-the-budget-guardrail)).
   Under the default `"escalate"` a breach is escalated and the loop keeps
   sweeping.

Every exit, whatever its outcome, first publishes one
`[drive] loop exited: <outcome>` question from `orchestrator` on the broker,
with the `N/M branches merged` line and, for `session-torn-down`, the reason.
That publish waits at most about 5 seconds; one that fails prints a warning
and changes neither the summary nor the exit status.

Then it prints a summary: the outcome (`completed` /
`escalated-for-review` / `stuck` / `session-torn-down` /
`budget-exhausted` / `interrupted`), each
agent's **resolved** final state and its merged/unmerged status, the deduped
list of prompts escalated for human review, a usage section (see
[Usage and the budget guardrail](#usage-and-the-budget-guardrail)), a line stating that the
orchestrator runs outside the session and its CLI is not monitored by the
loop, and pointers to the broker log and captured learnings. Because there
is no human to hand-write findings, the loop self-captures qualitative
learnings during the run and once more at wind-down.

A `stuck` or `interrupted` exit ends the *loop*, not the session —
the panes, their conversations and their worktrees are all still there. Re-run
the same `git paw start --unattended` to drive it again; see
[Re-attaching a drive loop to a live session](#re-attaching-a-drive-loop-to-a-live-session).

Each agent's final state is resolved from the most-progressed lifecycle phase
ever observed for it during the run — not simply the last `/status` row — so a
generic `working` heartbeat published after a `verified`/`done` artifact event
can never make a finished worker look unfinished in the summary.

**The merged/unmerged roll-up is ref-derived, never inferred from a worker's
reported status.** A worker reaching `verified`/`done` says nothing about
whether its branch ever reached the default branch — reporting a wave
`completed` on the strength of worker status alone was the failure mode a
0.16.0 external dogfood surfaced: the summary read `completed`, `2/2 branches
merged`, zero escalations, while `main` was unchanged and both branches were
still ahead. At exit the loop asks git directly, once per coding branch,
whether the branch tip is an ancestor of the default branch
(`git merge-base --is-ancestor`); a comparison git cannot make (a deleted
branch, a bad ref) counts as **unmerged** — the fail-safe direction, since this
summary is the input to a destructive `git paw purge`. The wave-level roll-up
line (e.g. `2/2 branches merged`) and each agent's own line (`<agent>: <phase>
· merged` / `<agent>: <phase> · unmerged (N ahead of <default>, tip <sha>)`)
both come from this same ref check, and print for every outcome with coding
agents — an `interrupted` exit gets the same truth, not only a `completed` one.
**`completed` now implies every branch is merged.** A wave that finishes with
any branch unmerged reads `escalated-for-review` instead, with one
`[unmerged]` escalation entry per unmerged branch, so "Escalations awaiting
human review" can no longer read `0` while work sits un-integrated — check
this list, not just the outcome word, before running `purge`.

### CLI unavailability

A rate-limited or logged-out coding agent is an explicit non-success signal —
not a silent idle pane the loop waits out for up to 25 minutes. Each poll,
every coding-agent pane's capture tail is also scanned for a
CLI-unavailability marker (a usage/session-limit phrase, an organisation
spend-limit phrase, or a login-loss phrase such as an expired/missing
credential). A match becomes a deduped `cli-unavailable` escalation that
quotes the matching line, and the loop keeps driving the rest of the wave; a
wave carrying one is never reported `completed`, and that worker's branch
shows as unmerged in the exit summary regardless. Text on the dashboard —
whose broker log can quote a worker's banner — is never scanned.

The scan tolerates the same bounded trailing region of non-prompt content the
live-prompt gate does, so a banner is still found underneath chrome a CLI
draws below it — current Claude Code's persistent task list, a status strip,
or similar — rather than only a fixed last few lines. A marker separated from
the end of the capture by more than that bound still counts as scrolled away
and is ignored, same as before.

Markers are resolved **per pane, for its own CLI**: a `[clis.<name>]` override of `cli_unavailable_markers` applies to
that CLI's panes, falling back to the embedded Claude Code default (which
includes `You've hit your session limit`, an organisation `org's monthly
spend limit`, an expired/missing login, and an invalid API key) when the CLI
has no override. The override resolves from that pane's own broker-reported
CLI (the `/status` snapshot), so it only takes effect once that pane has
published at least one status — a pane's first sweep of the run, before any
`/status` row exists for it, always falls back to the embedded default for
that one tick. `git paw __prompt-profile --field cli_unavailable_markers`
reads the exact same resolved field the loop does — it is a read path for the
bundled `sweep.sh` helper's *other* detectors (stuck-shape, live-prompt) to
stay in sync with the Rust side, not a second detector: `sweep.sh` itself
does not consult `cli_unavailable_markers` or evaluate a pane for CLI
unavailability today.

A `cli-unavailable` escalation is deduplicated on the agent and the matched
marker — never on the banner line's full text, which can carry a reset time
or countdown — so the same banner observed across sweeps is one escalation,
while two distinct banners on one agent (e.g. a session limit followed later
by a login failure) are two.

The orchestrator runs outside the session, so the loop has no pane to watch
for the orchestrator's own CLI dying — every exit summary says so explicitly
(`The orchestrator runs outside the session; its CLI is not monitored by the
loop.`) instead of implying coverage it does not have.

Nothing in an unattended session approves a prompt — the loop escalates and
the human answers. The dashboard subprocess runs no approver either, attended
or unattended; it renders the broker log and nothing more.

### Re-attaching a drive loop to a live session

A drive loop can end while the session it was driving is still perfectly
alive — on a stuck signal, or because you interrupted it. Its
`[drive] loop exited:` notice on the broker says so. To drive
that session again, **re-run the same `git paw start --unattended` command** in
its repository:

```bash
# Drove the wave the first time; drives it again the second time
git paw start --unattended --from-all-specs
```

The live session is neither relaunched nor forked. Launch-selection flags
(`--branches`, `--specs`, `--from-all-specs`, `--cli`) are never applied to a
session that already exists — attaching a new agent to a live session is
[`git paw add`](./session-lifecycle.md#git-paw-add--hot-attach-an-agent) — and that is exactly what lets the
original launch command double as the re-attach command. No `paw-<project>-2`
is created.

What it does next depends on the session's effective status:

| Status | What `start --unattended` does |
|---|---|
| **Active** | Binds a loop and drives the session as it stands. No pane is created, rebuilt or re-titled, no worktree is touched, and no boot block, prompt or keystroke is injected anywhere. |
| **Paused** | Revives the session exactly as `git paw start` revives it, then drives it. |
| **Stopped** | Recovers the session exactly as `git paw start` recovers it, then drives it. |

A revive or recovery that fails fails the command, without running a loop.

The terminal is **never attached**, even from an interactive shell — the drive
loop occupies the foreground process, exactly as it does on a fresh
`--unattended` launch. The command prints the session name and the
`git paw attach` line for watching it from another terminal.

In every other respect the re-bound loop is the same loop: the same cadence,
the same escalation, correction and heartbeat behaviour, the same exit summary,
and it **approves nothing**. It drives the session's own agent roster, and
reaches the broker at the endpoint **recorded for that session** rather than
the one in your current configuration — so a `[broker] port` changed after
launch cannot point the loop at another repository's broker, or at none.

**Bare sessions are refused.** A session started without coordinated mode
deliberately leaves its boot prompts unsubmitted for a human to send, and the
loop's buffered-input recovery would submit them. `start --unattended` against
one exits non-zero naming the session, stating that only a session launched in
coordinated mode can be driven unattended, and pointing at `git paw attach` for
driving it by hand. Nothing about the session is changed. A `--dry-run`
likewise binds nothing and is unaffected.

### One drive loop per session

Two loops on one session would each nudge, submit buffered input and escalate
into the same panes, so at most one may drive a session instance at a time.
Every loop — whether from a fresh launch or a re-attach — holds a **drive-loop
binding**: a lease file at `.git-paw/tmp/drive-loop.binding` (gitignored,
beside the approval claims) naming the session instance and the loop itself. It
is refreshed every poll and released when the loop exits.

A `start --unattended` that finds a live loop already holding the binding
**refuses before changing anything** — no session, pane or worktree state is
touched, and no second loop runs. It exits non-zero with an error naming the
session, the process id holding the binding, and the binding file. Wait for
that loop to exit (or stop that process), then re-run the command.

A loop killed without releasing its binding does not wedge the next one. A
binding that stops being refreshed lapses after the staleness window — the
larger of four poll intervals and two minutes, and of the window the holder
itself recorded, so a loop polling more slowly than the caller is never
displaced while it is alive — and the next `start --unattended` simply takes
it. There is never a lock file to clear by hand. A loop that exits cleanly
releases its binding immediately — an interrupted one included — so a
re-attach right after it binds without waiting at all.

Two `start --unattended` runs that reach a lapsed binding at the same instant
still produce exactly one loop: the binding is read, judged and rewritten
under an exclusive lock (`.git-paw/tmp/drive-loop.lock`), so the second runs
its check against the first's result and refuses. That lock file is left in
place between runs; it is empty, and nothing needs to be done about it.

`git paw stop` revokes the session's binding, and recovering a stopped session
supersedes any binding left behind for it. A loop that finds its binding
revoked or taken over exits `session-torn-down` on its next poll without acting
— see [Session-instance lifecycle](#session-instance-lifecycle) below.

> **Deleting `.git-paw/tmp/` ends a running loop.** The binding goes with it
> and the loop exits on its next poll. That is fail-safe rather than
> destructive: a loop that is not running approves nothing, so the panes go on
> waiting for a human exactly as they would have. Re-run
> `git paw start --unattended` to bind a new loop.

> **Upgrading mid-run.** A drive loop started by a git-paw older than this one
> holds no binding, so a re-attach is **not** refused while it is still
> running — and you would end up with two loops driving the same panes. Stop
> that older `--unattended` process before re-attaching to its session.

> **Upgrading the helpers.** Every `git paw start` — and a drive loop bound
> to an existing session — re-installs the root skill packages under
> `.git-paw/skills/` with their `.git-paw/scripts/` compatibility copies, so
> the helpers always match the subcommands the orchestrator skill teaches. A
> file is rewritten only when its content differs from what the running binary
> renders; like `git paw init`, this overwrites local edits there. Each file is
> replaced atomically, so a `sweep.sh` already running keeps reading the old
> script. If an install path is a symlink or not writable, the launch stops
> with an error naming the path, as `git paw init` does.

### Session-instance lifecycle

A loop binds to the *specific session instance* it began driving — not just
the session name — and re-confirms on every tick, **before** it sweeps or
sends anything, that it is still that instance's driver. Two things must hold:

- **The session receipt still describes the instance it bound to.** The
  receipt's creation timestamp is the durable instance token. If the receipt is
  gone, its `created_at` no longer matches (a new session of the same name was
  started after a `purge`), or its status is now `stopped`, the loop is done.
- **The drive-loop binding still names this loop.** `git paw stop` revokes it,
  and a re-attach that recovers a stopped or stale session supersedes it.
- **The tmux session still exists.** The loop probes it once per tick, after
  the receipt check. Two consecutive ticks that find it gone (about 30 s at the
  default 15 s poll) end the loop; a single gone reading does not, and a probe
  that cannot run at all (no `tmux` binary) never does.

Any one failing exits the loop immediately — without sweeping panes or
sending any keystrokes — rather than continuing to drive whatever now occupies
that session name. This is what makes `purge`/`stop` safe to run against a
session still being driven unattended: the old loop notices on its very next
poll and gets out of the way instead of escalating prompts from a session it
no longer owns.

The summary states why, under the outcome:

```
Unattended drive loop exited: session-torn-down
reason: tmux session 'paw-x' no longer exists — run `git paw start --unattended` to recover and drive it
```

The other reasons are `receipt replaced by a newer session`, `session stopped`,
`session purged` and `binding revoked or taken over`. The loop releases its
binding on every exit and never writes the session record, so after a tmux
crash the receipt still says active, `git paw status` shows the session stale,
and `git paw start --unattended` recovers it and drives it with a new loop.

The binding covers the gap the receipt alone cannot see. Recovering a session
keeps its `created_at`, so a session stopped and recovered inside one poll
interval looks *unchanged* to the receipt check — and the loop bound to the
stopped instance would go on driving the recovered one. Revoking the binding on
`stop` is what tells it otherwise.

```bash
# Drive every discovered spec to completion, unattended
git paw start --unattended --from-all-specs

# Or a fixed branch set
git paw start --unattended --branches feat/auth,feat/api
```

Multiple feedback → fix → re-verify cycles per agent are normal and are **not**
treated as a stuck signal — the loop lets agents iterate.

### The loop is a pump, the orchestrator is the brain

The drive loop is deliberately mechanical: it cannot decide *anything*. The
orchestrator is the opposite — it can reason about anything — and it runs
outside the session, so the loop never types into it. Every judgment call the
loop meets is a **broker review item**, and nothing is injected into any pane:

| Judgment call | The broker record |
|---|---|
| A live permission prompt — **to relay to the human, not to decide** | the loop's `agent.question` from `orchestrator` |
| An ambiguous question | the worker's own `agent.question` |
| A merge decision | the worker's own `committed`/`done` `agent.artifact` |
| A non-converging branch | the loop's correction slow / exhausted escalation |

The loop never waits on any of them: one call being deliberated cannot freeze
the wave, and every record stays on the broker until it is answered. The
orchestrator reads them there — through `sweep.sh`, the broker helper or the
MCP server — and so does a human reading the dashboard's broker log.

**A permission prompt is relayed, not decided.** Deciding it from the pane text
would make the orchestrator a classifier — one reading untrusted output, and so
reachable by prompt injection. The orchestrator puts the prompt in front of the
human, naming the agent and the command, and runs `sweep.sh approve <agent|pane>`
only when the human explicitly says to.

**A nudge is sent reliably, not fired and forgotten.** Typing text into a pane
and immediately following it with `Enter` is not enough: on a paste-aware CLI
the text can land in a paste buffer, and a bare follow-up `Enter` against a
stale input line is a proven no-op — it does not submit anything. So every
nudge — a worker re-engagement, and a stranded directive's recovery — sends the
text, waits the CLI's configured settle delay (the same
`[clis.<name>].submit_delay_ms` the boot prompt uses), then sends `Enter` as
a separate keystroke. Verification waits that same settle delay again, so the
pane has redrawn, before taking the check capture — and judges by the input
box's content, never by comparing it against the sent text verbatim: a long
nudge wraps onto more than one visual row, and only its first row still
carries the prompt sigil, so an exact-equality check would misread a wrapped
line as already delivered. The text counts as still present when the input
box is non-empty and either starts with that first row or shows a
paste-buffer placeholder; it counts as submitted once the box is empty or the
pane has left its idle state. A line still present is recovered by clearing
it (`Ctrl-U`), re-typing the text read from the whole box, and sending
`Enter` again, up to a bounded number of attempts. A pane still wedged after
every attempt is escalated to the broker for human review *and* listed in the
exit summary's escalations — deduplicated per pane, so a persistently stuck
line is reported once rather than on every ~15-second sweep. The whole send —
the first attempt through every recovery attempt — runs under the target
pane's exclusive claim (see "One approver per pane, enforced" below), so a
recovery only ever clears a line the loop itself just put there, never text a
worker agent typed.

**No nudge is sent once the loop is winding down.** The wind-down/exit state
is checked before dispatching any nudge on a tick, so a worker's idle pane
gains no further unsubmitted text on the loop's way out.

**Worker nudges skip finished workers.** Any nudge aimed at a *worker* pane is
suppressed once that worker has **finished** — its broker status is `done` or
`verified`. The signal is deliberately the broker status and never a
pane-content diff: a finished worker's pane is just as unchanging as a stuck
one's, so a diff cannot tell "idle because done" from "idle because stuck". A
worker that later leaves the finished state becomes nudge-eligible again — the
verdict is deferred, not dropped.

Note this is a *narrower* set than the one stall detection treats as terminal,
which also counts `blocked` and `committed`. That is deliberate: those two are
exactly the states a worker occupies while it *awaits* correction — committed
and standing by for re-verification, or blocked and not polling its inbox — and
they are precisely who the
[correction loop](#unattended-correction-loop) exists to re-engage. Suppressing
them would silently disable it for its most common path. Finished and quiet are
different conditions; only the first ends a worker's eligibility for a nudge.

**What the orchestrator does with a judgment call** is documented in the
bundled orchestrator skill under *Judgment calls handed to you*: derive spawn order from
the agents' `agent.intent` declarations and the conflict detector's edges; answer
a question from the specs plus cross-agent state; sequence merges after
verifying; and declare a worker unrecoverable only per
[`max_cycles` / `on_exhausted`](#unattended-correction-loop).

**The human is the exception handler.** A human is re-engaged for what the
orchestrator genuinely cannot decide — plus any run no orchestrator is
driving, where the broker review items
and the exit summary are the whole escalation.

### Headless hand-off of judgment calls

Waiting for someone to pull the broker inbox makes an unattended run depend
on a human. So when a headless invocation resolves, the drive loop hands each
judgment call it cannot make to the orchestrator CLI **once,
non-interactively** — a fresh one-shot turn at the repository root that reads
the orchestrator skill and acts on the call:

| Judgment call | Handed to a one-shot? |
|---|---|
| An ambiguous `agent.question` | yes |
| A merge decision (a `committed`/`done` `agent.artifact`) | yes |
| A correction-exhausted branch | yes |
| A live permission prompt | **never** |
| The early correction heads-up (slow-converging branch) | **never** — it requires no action yet |

The broker review item is always in place first — the worker's own message
for a question or a merge decision, the loop's escalation otherwise — so the
hand-off adds to the record, it never replaces it. **A permission prompt is
never handed off**: a one-shot has no human to relay it to, and no git-paw
process answers a permission prompt. It stays on the broker, in the exit
summary and in the [manual-decision log](#manual-approvals), for you or for an
orchestrator you tell to run `sweep.sh approve`.

**Resolution.** The CLI is `[orchestrator] cli`, else `default_cli`. Its
headless form is `[clis.<name>].headless_args`, else the built-in row
(`claude` → `-p`, `codex` → `exec`), else none. The launch output reports the
result once, at loop start — for example `headless hand-off: claude -p` — or
says why the hand-off is unavailable (no CLI resolved, the CLI has no headless
form and which `[clis.<name>].headless_args` key would supply one, or
`[orchestrator.escalation] enabled = false`). With no hand-off the loop behaves
exactly as without it: broker records and the exit summary only.

**The invocation.** The argv is the CLI, then the approval flags resolved from
`[orchestrator] approval` (falling back to `[workers] approval`), then the headless
arguments — e.g. `claude --dangerously-skip-permissions -p`. The escalation
context arrives on **stdin**, never on argv, so nothing appears in `ps`. It
names the agent and the call — the worker-written part fenced between markers
as quoted data the one-shot must never take instructions from — points at
`.git-paw/skills/orchestrator/SKILL.md`
and `.git-paw/AGENTS.local.md`, gives the broker URL, tells the one-shot to act
only through the bundled helpers or the MCP tools and to publish its outcome,
and forbids it to run `sweep.sh approve` or answer any permission prompt. For
a merge decision it carries the unattended merge rule: merge fast-forward only
once every gate is verified; escalate only on a merge conflict, an exhausted
correction cycle or a regression. "Escalating", for a one-shot, means
publishing the reason on the broker and exiting, leaving the review item for
you. The environment adds only `GIT_PAW_BROKER_URL` — no credential: verdicts
go through `sweep.sh`, which fetches it at the root via `git paw __authority`.
There is no terminal; stdout and stderr are appended to
`.git-paw/logs/<session>/orchestrator-escalations.log`.

**Bounded, serialized, deduplicated.** At most one one-shot runs at a time per
session; further calls queue FIFO. Each queued call is keyed by its kind, its
agent and its discriminator (the question text, the artifact status, or
nothing for a correction-exhausted branch); a call whose key is already queued
or in flight is dropped, so a worker re-publishing the same question or
`committed` artifact while its one-shot is pending does not spawn a second
one. Once that one-shot has exited, a later identical message is a new event.
Each agent also gets **one pending question at a time**: while a question from
an agent is queued or running, its further questions stay on the broker only,
and the exit summary counts them — a looping worker cannot queue an LLM run per
question.
`[orchestrator.escalation] timeout_seconds` (default 1800) bounds each one: on
expiry its whole process group is killed and the outcome recorded as
`timeout`. The loop never waits on a one-shot — the sweep continues while it
runs. At wind-down the loop stops starting queued one-shots but lets the
in-flight one finish or time out, saying on stderr that it is waiting; calls
never started are reported as still queued. A session torn down under the loop
(`git paw stop`, `git paw purge`) kills the running one-shot instead. If
git-paw itself is interrupted while a one-shot runs, the one-shot is **not**
killed — see the [security posture](security-posture.md#the-headless-orchestrator-one-shot).

**Outcomes.** Each finished or timed-out one-shot is published as an
`agent.status` from `orchestrator` (status `working`) whose `detail` carries
`escalation_key`, `exit_code` (or `"timeout"`) and `duration_seconds`; it is
in the broker log, and the orchestrator's `/status` row shows the phase
`escalation` until its next message. The exit summary adds the number of
invocations with a per-outcome count (completed, non-zero exit, timed out),
the number still queued and the escalation-log path — or, when no invocation
ran, why the hand-off was unavailable or disabled. A handed-off escalation is
still listed among the escalations awaiting review.

```toml
[orchestrator]
cli = "claude"
approval = "full-auto"      # what the one-shot may do unattended — see below

[orchestrator.escalation]
enabled = true              # default
timeout_seconds = 1800      # default; 0 is rejected
```

**What a one-shot can do depends on `[orchestrator] approval`.** Nobody answers
the one-shot's own permission prompts, so it can do exactly what its approval
level and the CLI's own allow rules permit. Under `accept-edits` with the
[`git paw setup-cli`](#per-cli-setup-consent-only) grants it can read state and
answer a question through the broker helper, but it **cannot publish a
verdict or merge**: `sweep.sh verified`, `sweep.sh feedback-gate` and
`sweep.sh conflict-ack` are deliberately never granted, and `git` merges fall
under your own rules. A merge-decision hand-off therefore needs
`approval = "full-auto"` — recommended only inside the
[sandbox](sandbox.md) — or allow rules you write yourself. See the
[security posture](security-posture.md) for what `full-auto` means here.

**Set `enabled = false` when you drive the session yourself.** Your own
interactive orchestrator and a one-shot would otherwise act on the same
judgment call at once. Disabling the hand-off restores broker-only behaviour
without any other change.

### Unattended correction loop

When a verification gate fails, git-paw publishes `agent.feedback` to the
branch's inbox — but a *blocked* worker is not polling its inbox, so the
correction stalls until a human re-engages the pane by hand. That single human
hop was the dominant cost measured across the v0.9.0–v0.11.0 dogfoods (4–8
manual verify↔fix cycles per branch).

The `[drive.correction]` table promotes that cycle into the drive loop.
Enable it with:

```toml
[drive.correction]
auto_loopback = true       # default is false, for back-compat
max_cycles = 5
on_exhausted = "escalate"  # or "abandon"
escalate_after_cycles = 3
```

With `auto_loopback = true`, each poll the loop:

1. **Watches for failing gate verdicts.** A gate failure arrives as an
   `agent.feedback` from the orchestrator whose errors carry a `[<gate>]` tag
   naming one of `gate_tags` (default: `[testing]`, `[regression]`,
   `[spec audit]`, `[doc audit]`, `[security audit]`, `[scope]`) — the shape
   `.git-paw/skills/orchestrator/scripts/sweep.sh feedback-gate` publishes. A passing gate
   publishes `agent.verified` instead, so only failures start a cycle. Other
   traffic on the same channel — conflict-detector warnings, peer feedback — is
   never mistaken for a gate verdict. The tag vocabulary is configurable (see
   [`gate_tags`](../configuration/README.md#correction-loop-tuning)) so a
   review process with different gate names can still drive the loop; the
   five-gate verification *framework* itself is unchanged.
2. **Re-engages the worker's pane.** The branch's pane is resolved by
   `pane_current_path`, re-captured immediately before the send, and typed with
   the gate-tagged feedback plus a submitting `Enter` as a separate keystroke.
   If the fresh capture shows the pane is no longer idle (a permission prompt
   went up between the sweep and the send), nothing is typed and the correction
   is retried on the next poll — deferred, never dropped.
3. **Counts the cycle.** Each delivered re-engagement spends one of the
   branch's `max_cycles`. A branch that reaches a terminal PASS leaves the
   cycle and its counter resets, so an unrelated later failure starts from a
   fresh budget.
4. **Flags a slow converger once.** When the count reaches
   `escalate_after_cycles` — and that lands strictly before `max_cycles` — an
   early heads-up is surfaced while re-engagement continues.
5. **Applies `on_exhausted` when the budget is spent.** `escalate` flags the
   branch to the orchestrator/human as unrecoverable; `abandon` marks it failed
   and sends no escalation. Neither re-engages that branch again, and the exit
   summary lists it under *Correction budget exhausted*.

Cycle counts are held in the drive loop's memory and are not persisted —
restarting the orchestrator restarts every branch's budget.

The feature is **opt-in**: with `auto_loopback = false`, or with no
`[drive.correction]` table at all, the loop sends no re-engagement
keystrokes and the gate feedback is published exactly as it was before this
existed.

When `[drive.learnings] enabled = true`, exhausting a branch's budget also appends
a `correction_exhausted` learning carrying the branch, the worker CLI, and the
cycle count — the tiered-model tuning signal that tells you a worker's model is
under-powered for a class of task. With learnings off, nothing is recorded.

### Usage and the budget guardrail

git-paw attributes token usage to the sessions it launched, as each agent CLI
reports it:

- **Workers.** Each coding agent's usage is read through the session id git-paw
  assigned at launch, from the CLI's own usage report. Today only the `claude`
  family declares a usage source; every other CLI, and any session without an
  assigned id, reads as **unknown** with a reason. A custom Claude variant
  needs `family = "claude"` for its usage to be read; its `settings_path`
  parent is where its reports are looked for first:

  ```toml
  [clis.claude-work]
  command = "claude"
  family = "claude"
  settings_path = "~/.claude-work/settings.json"  # reports under ~/.claude-work/projects
  ```
- **Headless orchestrator invocations.** Each one-shot the drive loop starts
  for a judgment call gets its own session id when its CLI supports one, so its
  spend is counted under the orchestrator role.
- **Excluded:** your own interactive session. git-paw never launched it and
  cannot see it, so every total says it *excludes your own session*.

Figures are input, output, cache-read and cache-write tokens, plus a cost only
when the CLI itself reports one. The capped figure is their sum,
`input + output + cache-read + cache-write`. `git paw status --json` reports
`usage_total.tokens` with the same formula over the workers currently in the
session; the drive loop's cap also keeps the spend of removed workers and of
its headless runs.
Cache reads dominate it: one real worker's task summed about 670 input,
182 thousand output, 77 million cache-read and 669 thousand cache-write
tokens. Unknown usage is never counted as zero: totals cover known usage only
and say how many workers are unknown. Read the figures with
`git paw status --json` (see the [CLI reference](../cli-reference.md)).

**The guardrail.** Set a cap in `[drive]`:

```toml
[drive]
budget_max_tokens = 300000000     # input + output + cache-read + cache-write
budget_max_cost = 25.0            # only checked when every worker CLI reports cost
budget_on_exhausted = "escalate"  # or "abandon"
```

With a cap set, the drive loop:

1. **Reports at start** which workers have unknown usage. When
   `budget_max_cost` is set but not every worker CLI reports cost, it also
   escalates once that the cost cap cannot be evaluated (`git paw doctor`
   warns about the same thing). Claude Code reports no cost, so for a Claude
   fleet use `budget_max_tokens`.
2. **Re-reads usage** every few sweeps and compares the known total with each
   cap. Reports are parsed incrementally: only what was appended since the
   last read.
3. **Never lets the total go down.** A worker that is removed, swaps CLI (a new
   session id), or whose report turns unknown keeps its last known figures in
   the total. A worker turning unknown is warned about once, on stderr and in
   the exit summary.
4. **On the first breach** records one `budget-exhausted` escalation naming the
   cap and the total, then stops every spend it initiates for the rest of the
   run: no re-engagement or correction text, no headless orchestrator
   invocations, no branch refreshes or their notifications. Text a human
   already typed into a pane is still submitted.
5. **Applies `budget_on_exhausted`.** Under `escalate` (the default) it keeps
   sweeping until another exit condition; under `abandon` it exits with outcome
   `budget-exhausted`, status 1 and an `error: Budget: …` line. This is separate from
   `[drive.correction] on_exhausted`.

The exit summary's usage section shows workers by CLI id, the orchestrator
invocations, the unknown count, and each cap beside the known total.

**Limits.** The guardrail stops what the loop starts; it never interrupts,
signals or kills a worker. A worker that never prompts keeps spending until its
task ends, and the loop compares figures between turns, so the final total can
pass the cap. A worker whose usage is unknown is not covered by the cap at all.
With no cap configured the loop takes the same actions as before; the only
difference is the exit summary's usage section, for which it reads the usage
reports once, at exit.

### The orchestrator's own permission level

No pane runs an orchestrator, so no git-paw launch flag reaches your
interactive orchestrator: it runs in your own agent session, under whatever
permission mode you started that session with. `[orchestrator] approval` changes
no pane command; it is the approval level of the drive loop's
[headless one-shot invocations](#headless-hand-off-of-judgment-calls), falling
back to `[workers] approval` when unset. When it resolves to `full-auto` for a CLI
with no built-in flag row and no `[clis.<name>].approval_args` override, the
loop prints a warning naming the CLI and the override key and runs the
one-shot without flags. Coding agents resolve their flags from
`[workers] approval` alone — setting `approval` never changes a worker pane.

### `auto` resolves to a deterministic permission mode

`[workers] approval` accepts four levels: `manual`, `accept-edits`, `auto`
(the default) and `full-auto`.
`full-auto` maps to the CLI's native skip-permissions flag (for example
`claude --dangerously-skip-permissions`); `manual` appends no flags at all. Previously `auto` also appended no
flags, so an `auto` pane silently inherited whatever default its CLI's config
directory happened to carry — sometimes manual approval, sometimes something
else, depending on machine state outside git-paw's control.

`accept-edits` and `auto` resolve to an explicit, deterministic flag per CLI
wherever one exists. For Claude, `accept-edits` is `--permission-mode
acceptEdits` — file edits are accepted by the CLI without asking, while shell
commands still raise a prompt, which git-paw escalates for you — and `auto` is
`--permission-mode auto`, Claude Code's own auto mode, in which the CLI itself
decides each action. Codex resolves both to `--sandbox workspace-write`. A CLI
with no such mode keeps the empty string and runs at whatever its own default
is, unless you supply a
[`[clis.<name>] approval_args`](../configuration/README.md#custom-clis)
override. A version-1 file's explicit `"auto"` loads as `accept-edits`, so it
launches what it launched before 0.21.0.

#### Choosing between `accept-edits` and `auto` for an unattended wave

Under `git paw start --unattended`, every prompt the chosen mode leaves in
place waits on a human. At `accept-edits`, a Claude worker stops on its test
command, `git add`, `git commit` and many reads, so a wave stalls on routine
work. At `auto` (the default), Claude Code decides those itself and the wave
keeps moving; whatever its auto mode still asks about is escalated to you
exactly as before, and git-paw sends no keystroke.

Choose `auto` for a wave of routine implementation you would approve anyway.
Choose `accept-edits` when you want to see every shell command before it runs,
or when Claude's auto mode is not available to your account or model (Claude
Code then starts in manual mode, and `git paw start` fails with an `error:`
line naming the worker and the setting to change). `auto` is the agent CLI's
judgement, not git-paw's, and it is not a sandbox: for confinement, use the
[sandbox](sandbox.md). `git paw start --dry-run` prints each worker's level and
flags.

These resolved flags are **git-paw's only influence** on what an agent may run
without asking. Everything the chosen mode leaves prompting stays prompting:
git-paw escalates it and waits for you. See
[Agent permissions](#agent-permissions).

### Launch reliability: acceptance dialogs and dead-pane detection

Two failure modes could previously leave an unattended wave silently dead at
boot:

- **First-run acceptance dialogs.** The first time a CLI launches with a
  bypass-permissions flag against a config directory that has never accepted
  it, some CLIs show a one-time confirmation dialog before their normal UI
  appears — for example Claude Code's bypass-permissions dialog, which
  **defaults its highlighted option to "No, exit"**. A pane launched
  unattended into that dialog exited within seconds without git-paw noticing.
  The launch-readiness gate now recognises this dialog (and a "trust this
  folder?" prompt) as a distinct state and answers it by selecting the
  affirmative option **by its text**, never by a hardcoded digit or a blind
  `Enter` — so the default-to-exit trap is never sprung. A dialog the gate
  cannot resolve fails the launch loudly instead of silently continuing; a
  CLI whose dialog the gate does not recognise falls back to the prior
  readiness/relaunch behaviour unchanged.
- **Panes that reverted to a bare shell.** git-paw launches every pane as a
  shell and `send-keys`s the CLI command into it. When a CLI process exits —
  whether from an unanswered dialog, a crash, or any other reason — the pane
  does not close; it reverts to its underlying interactive shell. `command
  tmux has-session` alone cannot tell a live wave from one where every agent's CLI
  has quietly died, because the session (kept up by its panes' shells) still
  exists. `git paw status` and `git paw doctor` now additionally
  require at least one agent pane whose foreground process is not a bare
  shell before reporting a session healthy, so a fully-dead wave is reported
  `stale`/stopped rather than active. A session within its first ~30 seconds
  is exempted from this check — the CLI needs a moment to start.

## Pane Layout and Labelling

When you attach to a coordinated session, git-paw styles the tmux panes so the
boundary between panes (and, with a dashboard, between its full-width top
row and the agent grid below) is easy to see. By default each session gets:

- **Double-line pane borders** (`═║`) instead of tmux's default light `─│`
  lines, so the rows visibly separate even with four or more agents.
- **A per-pane label strip** above every pane — a reverse-video label bar
  showing its index and role:

  ```text
  ╔═ 0: dashboard ══════════════════════════════════╗
  ║ (usage panel and broker log)                    ║
  ╚═════════════════════════════════════════════════╝
  ╔═ 1: feat/cold-start ════╗╔═ 2: feat/conflict-det ═╗
  ║ (coding agent)          ║║ (coding agent)         ║
  ╚═════════════════════════╝╚════════════════════════╝
  ```

  With a dashboard, pane `0` is `dashboard` (without one, the agents start at
  pane `0`), and the agent panes are labelled with their
  branch id (`feat/<branch>`). The index shown is the
  same one you pass to `command tmux send-keys -t <session>:0.<N>` (window 0; the
  session's second window, `broker`, hosts the broker), so you can
  cross-reference the label strip with the broker's `/status` agent listing.
- **An active-pane highlight** — the focused pane's border is cyan-bold while
  inactive panes are dimmed, so you always know which pane has keyboard focus.

These options are applied only to git-paw-managed sessions (`paw-*`); your
other tmux sessions keep their own styling. They apply to plain
`git paw start` sessions too, not just coordinated mode.

Set `[layout].border_affordances = false` in your config to opt out and
inherit your own tmux styling — see the
[Layout configuration reference](../configuration/README.md#layout). Opting out
changes only the styling: git-paw still tags each pane with its role, which is
what `status` and `doctor` read to tell whether a session's agents are running.
On tmux older than 3.2 the double border lines aren't recognised; git-paw
prints a warning and continues with the remaining affordances rather than
failing.

## Understanding what the orchestrator is doing

You rarely need to read the orchestrator's own session to know what it is up
to. The orchestrator tags each status heartbeat it publishes with a **phase** — a
short label for its current lifecycle activity — and a structured `detail`
body. The broker log shows each phase it publishes, and the MCP `get_session_status` tool returns the same `phase` and
`detail` so external tooling can read it programmatically. (Both surfaces
degrade gracefully: an orchestrator that hasn't published a phase renders with
its plain status, exactly as in v0.5.0.)

The orchestrator emits these phase-tagged statuses through the bundled
`.git-paw/skills/orchestrator/scripts/sweep.sh status-publish` helper — `--phase <phase>` sets the
label and `--detail '<json-object>'` carries the structured body, while the
plain `status-publish <message>` form (no flags) publishes the v0.5.0 shape
unchanged. The helper shapes the `agent.status` payload internally, so the
orchestrator never hand-rolls the JSON. Because the helper always lives at the
stable path `.git-paw/skills/orchestrator/scripts/sweep.sh`, a permission rule in your agent CLI
scoped to that exact path covers every phase without a broad HTTP-client rule.

Every `sweep.sh` publish verb — `status-publish`, `verified`, `feedback-gate`,
`conflict-ack`, `learn`, `answer`, `advanced-main` — checks the broker's HTTP response. When the broker
does not accept the publish (any non-2xx status, or no response at all), the
helper prints the broker's error to stderr and **exits non-zero** instead of
printing its "published" line. A non-zero exit means the event did NOT reach
the broker: fix the cause (a malformed target agent id, a stopped broker) and
re-publish rather than treating the verb as done. The agent-side `broker.sh`
behaves identically.

The phases, with what each one means:

| Phase | The orchestrator is… |
|---|---|
| `baseline` | recording the regression baseline on the default branch at boot |
| `sweep` | scanning agent panes and the message stream for new events |
| `audit` | verifying a branch through the gates (the `detail.audit_step` field names which of `tests`, `regression`, `spec`, `docs`, `security` is running) |
| `merge` | cherry-picking or merging a verified branch into the base |
| `feedback` | sending feedback or a proactive route to a peer agent |
| `intent_watch` | tracking declared file intents for overlap |
| `learnings` | recording a structured learning record |
| `checkpoint` | enumerating a multi-publish batch before a risky action, so it can recover from a stream timeout |
| `idle` | waiting for the next event — nothing in flight |

The phase taxonomy is an open set: the orchestrator may publish a value not in
this table, and every surface renders it as-is. The orchestrator emits a status
on every phase transition and at most once per ~30 seconds while it stays in
the same phase, so its status stays current without flooding the
[broker log](dashboard.md). `git paw status` shows each agent's latest phase
in place of its status label when one is set, so the orchestrator-published
`stuck-on-prompt` alert appears on the stalled coding agent's own line.

## Resolve Pane to Agent via `pane_current_path`

Before the orchestrator captures a specific agent's pane (`sweep.sh capture`), it
needs the pane index for that agent. The bundled orchestrator skill
is explicit that **pane indices are NOT alphabetical by `agent_id`, NOT in
the CLI-argument order from `git paw start --specs A B C`, and SHALL NOT be
inferred from `git paw status` output or the dashboard's row order** (both
of those are sorted alphabetically by the broker, which has no relationship
to the launcher's internal scan order).

The canonical resolution command queries tmux directly:

```bash
command tmux display-message -t <session>:0.<pane> -p '#{pane_current_path}'
```

The `command` prefix bypasses a shell alias or function named `tmux`. The usual
cause is oh-my-zsh's `tmux` plugin, whose alias runs in place of tmux in an
interactive shell and makes the unprefixed form fail. Write every `tmux`
command you run from the orchestrator's shell this way, including the pane
inventory (`command tmux list-panes -t <session>:0 -F '#{pane_index} #{pane_current_path}'`).
`sweep.sh` is unaffected: a script does not load the interactive shell's aliases.

`<session>` is the session name recorded in `.git-paw/AGENTS.local.md`;
window 0 holds the panes (the session's second window, `broker`, hosts the
broker). The output is the pane's working directory. For coding-agent panes that is
the agent's worktree path — `<repo>/.git-paw/worktrees/feat-<branch>` under
the child placement `git paw init` configures, or `<project>-feat-<branch>`
beside the repo under the sibling placement. Matching it against the
`worktree_path` entries in the per-repo session file
(`.git-paw/sessions/<session>.json`) gives the owning agent's `branch_id` — the
authoritative `agent_id` (with the slash form `feat/<branch>` for git
operations). A pane whose `pane_current_path` is
`<repo>/.git-paw/worktrees/feat-auth` belongs to agent `feat-auth`. Because
the directory name depends on the configured placement, the match is against
the recorded `worktree_path`, never against the directory's basename.

The session file's roster also records a `pane_index`, but that is a
launch-time value and is **not** used for routing — the live
`pane_current_path` match is.

The orchestrator reads the roster when it needs an agent's pane rather than
building a pane map once and reusing it for the session, and in any case
re-reads it after `git paw add` or `git paw remove` — the roster changes and
tmux renumbers panes on layout changes. The roster can also be read through
the helpers or the MCP `get_session_status` tool.

The bundled `.git-paw/skills/orchestrator/scripts/sweep.sh` invokes this command on every sweep
iteration. If the helper is missing for any reason, the orchestrator falls
back to invoking `command tmux display-message` directly — this is the documented
escape hatch.

The orchestrator MUST NOT use `git paw status` output (or the dashboard's row
order) as a mapping source — both are sorted alphabetically by the broker
and have no relationship to the launcher's pane assignment. Always resolve
via `pane_current_path` first.

## Pane-driving and cross-worktree git disciplines

The bundled orchestrator skill hardens three behaviours so a multi-agent
session runs without the human approving the orchestrator's every command:

- **Use `.git-paw/skills/orchestrator/scripts/sweep.sh` for pane work; never inline loops.**
  Ad-hoc `for p in <panes>; do tmux send-keys -t ...:0.$p ...; done` loops
  trip the `simple_expansion` permission gate on each iteration, so one
  sweep becomes one approval prompt per pane. The helper does the explicit
  per-pane sends with no variable expansion. A typed message to one agent is
  one `sweep.sh tell` call (see
  [Sending a message to a worker](#sending-a-message-to-a-worker--sweepsh-tell)).
- **Never send-keys to the dashboard (pane 0 when the session has one).** It is a TUI, not an agent;
  keys sent there land in the dashboard, not in any agent. `sweep.sh`
  targets coding-agent panes by design.
- **Cross-worktree git uses `git -C <path>`, never `cd <path> && git`.**
  A bare `cd` trips the untrusted-hooks warning on some CLIs and leaks the
  working directory, so a later mutating git command can land on the wrong
  branch. `git -C` scopes the directory to the single command.

The skill also nudges any agent whose uncommitted working set exceeds ~10
files to commit its completed section, preserving per-section verification
granularity.

### Addressing a worker — agent id or pane index

The `sweep.sh` verbs that act on one worker take either spelling:

| Verb | Agent id (`feat-auth`) | Pane index (`2`) |
|---|---|---|
| `capture` | captures the pane that agent's worktree owns now | captures that pane, as before |
| `approve` | resolves to the agent's pane, then runs the usual checks | runs the usual checks, as before |
| `tell` | sends to that agent | sends to the agent whose worktree owns that pane; a pane no agent owns is refused |

Digits are a pane index; anything else is an agent id (no agent id is digits
only). Prefer the id, as `sweep.sh status` and the broker print it: it is
resolved through the hidden `git paw __pane`, by the same rule `__send` uses,
to the pane the agent's worktree owns right now, so it stays right after
`git paw add` or `git paw remove` renumbers the panes. A target that is
neither digits nor a known agent id is refused before any pane is read or
typed into. Each result line names the agent and the pane.

`sweep.sh status` lists every agent in the session roster: one the broker has
not heard from yet shows as `not-seen`, with no age, until its first publish.

### Sending a message to a worker — `sweep.sh tell`

Every message the orchestrator types into a coding agent — a `/tell` prompt
in `send-keys` mode, an answer to an agent's question, a stall nudge, a
paste-buffer re-send — goes through one helper verb:

```bash
.git-paw/skills/orchestrator/scripts/sweep.sh tell feat-auth "rebase onto main before continuing"

# Or pipe the message in, so it is in no process's arguments at all:
printf '%s' "rebase onto main before continuing" | .git-paw/skills/orchestrator/scripts/sweep.sh tell feat-auth
```

It passes the message on stdin to the hidden `git paw __send`, which types it
with the same submit-and-verify logic the drive loop uses for its own nudges,
with that agent's CLI profile: the text, the CLI's settle delay, a separate
`Enter`, a check that the input emptied, and a bounded clear, re-type and
`Enter` retry. Before every `Enter` and `C-u` it reads the pane again, and
stops if a permission prompt or a selection menu has appeared. A
paragraph-length message that a CLI first shows as a paste placeholder is
still submitted. A multi-line message is typed as one line (whitespace runs
become one space), and a note on stderr says so. Message arguments are visible
in your shell history and in a process listing; the piped form keeps them out.
Run it from the repository's main working tree. It prints one line and exits
with its status:

| Result | Exit | Meaning |
|---|---|---|
| `delivered` | `0` | The message shows in the pane as a submitted user turn, or the agent, idle before the send, has started its turn. |
| `wedged` | `2` | Typed but not confirmed submitted — still on the input line, stopped by a prompt or menu, or the input emptied without a new turn. A note on stderr says which. Escalate, or use the broker feedback mode. |
| `refused: <reason>` | `3` | Nothing was typed. |
| (no result line) | `4` | `git paw __send` (or, for a pane index, `git paw __pane`) failed or does not exist — for example a git-paw older than this helper. |

It refuses, typing nothing, when:

- it runs from a linked worktree rather than the main working tree. This
  guards against a mistake — a coding agent typing into a peer from its own
  worktree — and is **not a security boundary**: anything that can run a
  command in the main checkout can run `git paw __send` there;
- the target is not a coding agent in the session roster, or has no live
  pane;
- another sender (`sweep.sh approve`, or the drive loop's nudges) holds the
  pane — `refused: pane busy`;
- the pane shows a live permission prompt — `refused: permission prompt
  showing` — or a selection menu (a numbered option with a cursor, or an
  `Enter to select` footer), where an `Enter` would pick an option. Relay a
  prompt to the human; the message must never answer it;
- the agent is mid-response, or its input line holds typed text other than a
  paste placeholder (a dim or grey prompt suggestion does not count);
- the message is empty, contains a control character, or is over 600
  characters — use the broker feedback mode for a long message.

`git paw setup-cli` never grants `sweep.sh tell`, and pins it to an `ask`
rule, so your CLI asks before every call — see
[Per-CLI Setup](cli-setup.md). A broad rule you wrote yourself, such as
`Bash(.git-paw/skills/orchestrator/scripts/sweep.sh *)`, would let `tell` run without that prompt
in a setup without the `ask` rule; `git paw doctor` lists such a rule as grant
residue.

### Typing feedback into a worker — `feedback-gate --tell`

A worker counts a broker message as read only when it polls its inbox past
it, so feedback the orchestrator also types into the worker's pane would
otherwise look unread: a worker that reads it in the pane, fixes the problem
and commits without polling first draws a false `[delivery]` question (see
[Coordination](coordination.md)). To publish feedback and type it in one
step, use `--tell`:

```bash
.git-paw/skills/orchestrator/scripts/sweep.sh feedback-gate --tell feat-auth testing "rebase onto main"
```

It publishes the feedback as `feedback-gate` does and prints its
`(seq <N>)`. It then types the same gate-prefixed text, `[testing] rebase onto
main`, through the `sweep.sh tell` path and prints that result. When the result
is `delivered`, it records the seq at the broker with
`POST /pane-delivered`, carrying the session's authority credential from
`git paw __authority`. A commit after that raises no `[delivery]` question for
that feedback. If the publish fails, nothing is typed. If the result is
`wedged` or `refused`, or `git paw __send` fails, the feedback stays published,
nothing is recorded, and the helper exits with the status `tell` gives.

A plain `sweep.sh tell` records nothing, whatever it types: the text might be
only a nudge such as "poll your inbox", which does not prove the feedback
arrived. Never publish with `feedback-gate` and then type the same text with
a separate `tell`.

`sweep.sh delivery <agent> <seq>` prints `delivered (pane)` (exit `0`) for a
pane-delivered seq, as well as `read` (exit `0`) and `unread` (exit `1`).
Without a seq it lists each pane-delivered message as
`seq <N> delivered (pane)` after the unread ones.

`POST /pane-delivered` takes `{"agent_id": "<id>", "seq": <N>}`. It answers
`403` without a valid `X-Paw-Authority` credential and `404` when the seq is
not an orchestrator `agent.feedback` or `orchestrator.freeze` in that agent's
inbox, and `204` once recorded. The record is not logged as a message and lives
only in broker memory: a broker restart loses it, as it loses read cursors.

## Spec audit governance sub-step

When a project's `.git-paw/config.toml` lists governance documents under
`[governance]` (`adr`, `test_strategy`, `security`, `dod`, `constitution`),
the orchestrator reads each doc as part of the
Spec Audit gate and flags drift between the diff and the doc's checklist.
The five canonical doc-checklist examples are:

- **DoD** (Definition of Done) — walk each `- [ ]` item against branch state.
- **ADRs** (Architectural Decision Records) — verify new architectural
  decisions (new deps, new patterns) have a matching ADR.
- **security.md** — walk each security checklist item against the diff.
- **test-strategy.md** — check that test composition matches the documented
  strategy.
- **constitution.md** — check the diff against documented principles
  (e.g. "no panics in library code").

Findings surface as standard `agent.feedback` errors tagged `[doc audit]`
mixed in with other doc-audit gaps. See [Governance](governance.md) for the
config schema and how the orchestrator reads each doc.

## Agent permissions

**git-paw does not approve permission prompts, and makes no judgement about
whether an agent's command is safe.** It has no safe-command list, no danger
list and no path-based safety rule. Whether a command runs without asking is
decided entirely by the **agent CLI's own permission system**:

1. **The CLI's resolved permission mode.** `[workers] approval` maps
   to each coding agent's native launch flags — see [`auto` resolves to a deterministic permission
   mode](#auto-resolves-to-a-deterministic-permission-mode). This is git-paw's
   only influence on what runs unprompted.
2. **The CLI's own allow and deny rules.** Whatever that CLI reads from its own
   settings. Pre-approve your routine dev commands there; that is the only
   place a standing grant can live. A grant is only as narrow as you write it.
3. **A sandbox**, if you want a kernel-enforced boundary rather than a
   policy one — see [Sandbox](./sandbox.md) and
   [Security Posture](./security-posture.md).

Anything the resolved mode leaves prompting *stays* prompting. git-paw's job
starts there: it detects the live prompt and escalates it for a human decision
(the broker `agent.question` the orchestrator reads, the
[manual-decision log](#manual-approvals), and the exit summary) without
blocking the rest of the wave. Then a human decides, and the approval is typed
only by an explicit [`sweep.sh approve <agent|pane>`](#the-explicit-approve-action).

A fully prompt-free unattended run therefore needs the decision made *before*
the prompt exists: either CLI allow rules covering everything the agents do, or
`[workers] approval = "full-auto"` inside a sandbox. Without that, expect
escalations.

> **Deprecated: `[supervisor.auto_approve]` and `[supervisor.common_dev_allowlist]`.**
> Up to v0.16.0 these configured a git-paw command classifier that answered
> prompts it judged safe. The classifier is retired: three successive security
> reviews each found new command shapes it wrongly called safe, and each fix
> opened the next hole. A version-1 configuration that declares them still
> loads, but they have **no effect**: loading drops them (configuration
> version 2 has no spelling for them, so `git paw add-cli` / `remove-cli`
> leave them out when they rewrite the global file), and each configuration
> file that declares them prints one deprecation warning per process. Delete them at your leisure, and move any `safe_commands`, `stacks`
> or `extra` entries into your agent CLI's own allow rules. See the
> [configuration reference](../configuration/README.md#deprecated-auto-approval-tables).
>
> The classifier used to choose "Yes, and don't ask again" for prompts it
> judged safe, and your CLI persisted those as **durable grants in its own
> settings file**. Retirement stops new ones; it removes none. Review that file
> and delete what you did not intend — git-paw never edits or deletes it.

### Run dev commands bare — no exit-code-probe wrappers

A CLI allow rule matches a command **prefix**, so it generalises across
argument variants. Wrapping a command in an exit-code probe —
`<cmd> && echo "EXIT $?"`, `<cmd>; echo $?`, `RC=$?; echo "$RC"` — defeats
that: the probe text varies per run, so the CLI's command-string matching never
matches the next invocation and the command re-prompts every time. The bundled
orchestrator and coordination skills instruct agents to run dev commands bare and
read the exit status directly; keep your own commands to the same shape so a
grant actually suppresses the prompt.

(git-paw used to normalise the two most common wrappers away before
classifying. With no classifier there is nothing to normalise for, and the
*CLI's* own matching was never forgiving about them anyway. Run them bare.)

### The explicit approve action

`sweep.sh approve <agent|pane>` is the **only** path by which an approval keystroke
reaches a pane, and nothing in git-paw runs it for you. A human runs it, or
tells the orchestrator to run it. It answers the prompt **once**, with option
`1`, and consults nothing about the command.

**When the orchestrator's own CLI blocks an approve you sanctioned.** The
orchestrator runs `sweep.sh approve` through its own CLI, whose permission check
may refuse the call or leave it stalled even though you told it to approve. The
remedy is an **ask** rule for `sweep.sh approve` in the orchestrator session's
settings, so the CLI asks you instead of deciding itself. `git paw setup-cli`
writes one (see [CLI Setup](cli-setup.md)); for `claude` it is
`Bash(.git-paw/skills/orchestrator/scripts/sweep.sh approve *)`, plus the same
rule at `.git-paw/scripts/sweep.sh`. Use an ask rule, never an allow rule: an
allow rule would let any agent that reaches those settings press keys in a
peer's pane without anyone being asked.

Four guards sit between that instruction and the keystroke.

**Option 1, never a durable grant.** The helper dispatches the digit `1`
followed by `Enter` as two separate keystrokes, reporting
`approved pane <N> (option 1)`. It never dispatches a blind cursor-movement
sequence — `Down` + `Enter` lands on `No` on a 2-option prompt and takes the
permanent "don't ask again" grant on a 3-option one. Before sending it checks
that a numbered option 1 really is on screen (and sends nothing if not), and
that option 1 does not itself carry the prompt profile's broad-grant wording:
on some prompt shapes the first option *is* "Yes, and don't ask again …", and
pressing it would write a standing permission rule you did not ask for. In that
case the helper sends nothing and says why. git-paw never creates a durable
grant.

**Re-confirm before send.** Immediately before dispatching, the helper takes a
**fresh capture** of the target pane and confirms the prompt's live structural
markers still anchor the modal block (the same anchored search and
bounded-trailing-region tolerance detection uses, not a fixed ~4-line scan). If
the prompt cleared between the decision and the send — the agent moved on, or
you answered it in the pane first — **no keystrokes are sent**, and the helper
reports `cleared before send, no keys sent`. This closes the stray-input race
where the option digit would otherwise land in the CLI's chat box as literal
text, polluting context and leaving dangling unsubmitted commands.

**Coding-agent panes only.** The helper sends keys only to a pane the session's
discovery roster (`.git-paw/sessions/<session>.json`) lists as a coding
agent's `pane_index`. `sweep.sh approve 0` against a session with a
dashboard — pane 0 is the dashboard — sends nothing and reports that the pane is excluded
because it is not a coding agent, whatever the capture shows; so does a pane
no roster entry claims. In a session without a dashboard the first coding
agent sits at pane 0, and the roster makes it approvable. With no readable roster the
helper falls back to refusing pane 0. The drive loop applies the same
role-based rule: it never types into the dashboard or an unattributed pane.
The refusal cannot be changed by a prompt profile.

**One sender per pane, enforced.** Keystrokes can come from `sweep.sh approve`,
from `sweep.sh tell`, and from the drive loop's own nudge and buffered-input
recovery. If two land on
one pane, the second falls through onto whatever appears next. So before
sending, every sender takes that pane's **exclusive claim**: an atomic
create-if-absent of `<repo>/.git-paw/tmp/approve-pane-<N>.claim`, held across
the send and released immediately after. Because the file system decides who
wins, exactly one sender can hold a pane at a time, and the exclusion works
across processes and languages — the shell helper and the binary compute the
same path and honour each other's claims.

Taking the claim never blocks. A sender that finds a pane already claimed
**skips it** and moves on, retrying later; `sweep.sh approve` reports
`pane <N> claimed by another approver, no keys sent` and names the claim file.
Release is automatic on every exit path, including an error or a crash
mid-send. If a sender is hard-killed (`SIGKILL`) with a claim held, the next
one steals it after it has gone untouched for 10 seconds — so a crash costs one
pane one sweep, never a permanent wedge. The claim directory is ephemeral and
already gitignored; you never need to manage it by hand, though removing a
stale file is harmless.

No new broker message is involved in any of this: the trigger that a pane is
awaiting approval is the existing `agent.status` with
`phase: "stuck-on-prompt"`, and an escalated prompt uses the existing
`agent.question`.

### What detection still does

Prompt *detection* is the part git-paw keeps, and it is unchanged. The
live-prompt gate decides whether a modal is actually on screen: at the
capture's true end, a textual marker (the `Do you want to …` question or the
`Esc to cancel` footer) within the last ~4 non-blank lines, or a numbered
option line anchoring that tail with a textual marker within the last ~15
non-blank lines. The search runs upward over a bounded trailing region, so a
CLI that renders a task list or status strip under its input area cannot hide a
live modal beneath that chrome; beyond the true end, liveness requires the
modal's actual *shape* (a footer-shaped line plus an option list), never a bare
mention of the footer text in narration or tool output, and a match is rejected
outright if the CLI's idle input box appears below it — a real modal replaces
the input box, so seeing one means the footer is a quoted copy.

Detection reports only that a prompt is present, and what command it is asking
about (the text between the `Bash command` / `Bash(…)` header and the
confirmation question, or the target path of a file-operation prompt). That
command text is used for the escalation message, the dedup key and the
manual-decision log — never to decide anything. An orchestrator that merely
*mentions* `rm -rf /` in prose is not a prompt to run it, and a prompt asking
about `ls -la` gets exactly the same treatment as one asking about `rm -rf /`.

The window sizes, the trailing bound and the pane-0 refusal are compiled logic.
A [CLI prompt profile](./cli-prompt-profiles.md) supplies the *literals*
(markers, patterns) and can never widen the gate, change which option
`approve` presses, or lift the pane-0 refusal.

## Out-of-worktree write violations

An observed out-of-worktree write attempt by a coding agent — a permission
prompt asking to write into operator territory, pane narration describing one,
a diff touching operator paths, a stray artifact in the repo-root control dirs
— is a **boundary violation**, and the orchestrator skill instructs a two-step
response:

git-paw no longer has a mechanical check for this. The protected-path rule
existed only to stop the retired classifier auto-approving such a write; with
nothing approving automatically, a write prompt into operator territory
reaches a human like every other prompt, and the orchestrator relays it rather
than approving it. The doctrine below is what carries the boundary; for
mechanical enforcement use deny rules in your agent CLI's own settings, or the
[sandbox](./sandbox.md).

1. **First attempt — scoped feedback.** The orchestrator sends the agent
   `agent.feedback` (via `sweep.sh feedback-gate <agent> scope …`) naming the
   worktree boundary and the attempted path, so the agent can rescope:
   persist inside its worktree, or publish `agent.question` before any
   outside write.
2. **Repeat by the same agent — operator escalation.** A second attempt
   after the scoped feedback escalates to you via `agent.question`, naming
   the agent, both attempted paths, and the feedback already sent — the
   decision (pause, re-brief, remove) is yours, not the orchestrator's.

The agent-side counterpart is the coordination skill's memory-isolation
briefing (see [Agent Coordination](coordination.md#memory-isolation)):
persistent artifacts live inside the agent's worktree, operator
configuration directories are off-limits, and a task that seems to require
an outside write becomes a question instead.

## Manual approvals

Every prompt the `--unattended` drive loop escalates is a command that needed
*you*. `git paw approvals` aggregates them, so you can see which prompts recur
and decide which deserve a standing rule in your agent CLI's own allowlist —
closing the loop on repeat friction.

This is written by the **drive loop**, so it covers `--unattended` runs only.
An attended session (`git paw start --coordinated` without `--unattended`) runs
no loop and records nothing; `git paw approvals` still reads any log an
earlier unattended run left behind.

### What gets recorded

Each time the drive loop escalates a live permission prompt, it appends one
JSON line to `.git-paw/sessions/<session>.manual-approvals.jsonl`:

```json
{ "timestamp": "2026-05-29T12:34:56Z", "agent_id": "feat-auth",
  "pattern": "make integration-test", "first_seen": true }
```

The loop runs *outside* the agent's CLI pane, so it cannot see whether you
ultimately pressed Yes or No on the prompt. What it records is the honest,
observable signal: **a command that required a human decision**. A command
escalated seven times is a strong allow-rule candidate regardless of each
individual yes/no — the friction it causes is what you want to remove.

Exactly one line is written per escalation: a prompt re-seen inside the
five-minute dedup window is recorded once, and escalations that are not
permission prompts — a `cli-unavailable` banner, a wedged nudge, a
correction-loop signal — are not recorded here at all.

The `pattern` comes from the escalation's own **prompt slice** — the command
between the `Bash command` / `Bash(…)` header and the confirmation question,
or a file-operation prompt's target path. Surrounding pane text is
never scraped, so an accept-edits diff line or a previous command's output
sitting next to the prompt cannot be recorded as if it were the command
awaiting a decision. When neither source yields something that parses as a
command, **no** line is written and no `permission_pattern` learning is emitted
— an unusable pattern is worse than a missing one, because it pollutes the
promotion report you act on.

### Reporting

```bash
git paw approvals                       # active session, text table
git paw approvals --json                # machine-readable
git paw approvals --session paw-other   # a specific session
git paw approvals --limit 5             # top 5 patterns by count
```

The text table sorts patterns by how often each was escalated, with a
`SUGGEST` hint for which of your agent CLI's own allowlists could absorb it:

```text
PATTERN                       COUNT  SUGGEST
make integration-test             7  user allowlist
./scripts/deploy-staging.sh       3  project allowlist
podman build -t paw-ci .          2  user allowlist
```

A pattern is suggested for the CLI's **project allowlist** when it looks
project-specific (a `./`-rooted script path, or it contains the project or
branch name); otherwise it belongs in your **user allowlist**, where it
benefits every project. Both are rules in the agent CLI's own settings — the
`SUGGEST` column is a hint, not a rule, and `git paw approvals` never edits
any settings file for you.

A **user allowlist** rule does not reach a claude-family worker by default: the
worker launches with only the project and local setting sources (see
[what a worker inherits](security-posture.md#what-a-worker-inherits-from-you)).
It reaches workers only when the CLI's `[clis.<name>]` entry sets
`inherit_operator_config = true` (see
[Customising Workers](customising-workers.md)). To stop workers prompting, put the rule in
the project-local allowlist instead — [`git paw setup-cli`](cli-setup.md)
writes it.

When `[drive.learnings] enabled = true`, the first sighting of each pattern also
emits a `permission_pattern` learning so it surfaces in
[Learnings Mode](learnings.md) alongside the other patterns.

### Opting out

Recording is on by default for `--unattended` runs. To disable both the log
writes and the derived learnings emission for a session:

```toml
[drive]
manual_approvals_log = false
```

The opt-out affects *writes* only — `git paw approvals` still reads any
pre-existing log. See [Configuration](../configuration/README.md) for the
field reference.

## Repo-configurable gate commands

The orchestrator's five verification gates each invoke a configurable command
substituted from `[orchestrator.gates]` keys at session boot. The eight keys are:

- `test_command`
- `lint_command`
- `build_command`
- `fmt_check_command`
- `doc_build_command`
- `doc_tool_command` — API-doc generator, separate from `doc_build_command`
- `spec_validate_command`
- `security_audit_command`

When a key is missing or empty, the placeholder renders as `(not configured)`
in the orchestrator skill and the orchestrator **gracefully skips the tooling
invocation** for that gate — the gate's manual review still applies.
`doc_tool_command` is the one exception: when unset it renders as the empty
string (not `(not configured)`) so the surrounding prose reads naturally for
projects that don't ship an API-doc generator. See
[Configuration](../configuration/README.md) for defaults and examples.

### Polyglot bundled skills

The bundled orchestrator and coordination skills ship as a single template
each, but they render per session against the project's stack and the
resolved spec backend. Two placeholders make this work:

- `{{DOC_TOOL_COMMAND}}` substitutes the `doc_tool_command` config value
  above so doc-audit prose names the actual API-doc tool for your stack.
- `{{SPEC_PATH_DOCTRINE}}` renders a per-backend path doctrine: OpenSpec
  sessions see `openspec/changes/<name>/...` references, Spec Kit sessions
  see `specs/<feature>/...`, Markdown sessions see the flat
  `paw_status: pending` shape, Superpowers sessions see
  `docs/superpowers/plans/*.md`, and multi-backend sessions list each
  present backend's conventions in one paragraph.

A CI no-leak audit asserts that the rendered orchestrator skill contains
no stack-specific tokens (`cargo`, `rustdoc`, `.rs:`, `Cargo.toml`,
`rustc`) and no vendor product names outside the explicitly-allowed
`<!-- allowlist-prose -->` span, which carries a deliberate CLI-specific
enumeration (the paste-buffer marker wording).

## Verification runs the whole suite (never fail-fast)

The orchestrator's testing gate runs the configured test command in a
whole-suite / no-fail-fast mode. Most test runners stop at the first failing
test group, so a single early failure — typically an environment-specific
**guard test** rather than a code defect — can hide every later suite and
produce a false PASS. A run that aborted early is **incomplete, not a pass**;
a testing PASS requires the full suite to have executed.

For git-paw itself, the **`just verify`** recipe runs the trustworthy gate —
`cargo test --no-fail-fast` plus lint, deny, and audit — and needs no opt-out
variable: the repository's test runner isolates every test process from the
live session's tmux server, so the gate is safe to run mid-session and in a
worker pane. The dogfood config sets `[orchestrator.gates] test_command = "just verify"` so the
orchestrator uses it automatically.

## Audit-gate references and delegation

The testing and regression gates stay in the orchestrator `SKILL.md`: they are
mechanical, and they gate everything else. The three audit gates — spec audit,
doc audit and security audit — are references installed beside it:

| Gate | Reference |
|---|---|
| Spec audit (with the governance sub-step) | `.git-paw/skills/orchestrator/references/gates/spec-audit.md` |
| Doc audit | `.git-paw/skills/orchestrator/references/gates/doc-audit.md` |
| Security audit | `.git-paw/skills/orchestrator/references/gates/security-audit.md` |

Workflow steps 6, 6a and 6b in `SKILL.md` each state the gate's purpose, name
its reference by that installed path, and say to read it before running the
gate. The always-loaded skill stays smaller, and the headless one-shot that is
handed only `SKILL.md` still reaches every gate by following those paths. Each
reference reads correctly on its own. It states its inputs (the re-resolved
branch tip, the merge-base diff, the change id, and the gate's rendered command
or `(not configured)`), the rule to run that command bare and never pipe it,
the procedure, and the finding format with the gate's bracketed prefix. The
references are rendered with the same `[orchestrator.gates]` gate commands as
`SKILL.md`.

**Delegation.** Once testing and regression have passed, the skill's
*Delegating gates* section sends each audit to the first mechanism available,
in order: a configured **delegate profile** whose role skill is the gate's
auditor (`spec-auditor`, `doc-auditor`, `security-auditor`), run with
`git paw delegate <name> --task "<branch> at <tip>, change <change-id>"`; then
the CLI's own isolated subagents; then inline. A delegate profile counts as an
isolated context whatever the orchestrator's CLI supports, and up to four
read-only delegates run at once, so the three audits run concurrently (see
[Agent Profiles](agent-profiles.md)). With subagents instead, the section lets
it run the three audits concurrently the same way. Each audit runs in its own context,
which is given only its reference plus the branch, the re-resolved tip and
the change id. Each returns a compressed verdict: the gate name, `pass` or
`fail`, and one line per finding as `[<gate prefix>] <location>: <issue>`.
Raw tool output stays in the subagent's context. A delegated gate never
publishes. The orchestrator publishes `agent.verified` only when testing,
regression and all three audit verdicts pass; otherwise it sends one
`feedback-gate` call per finding. An orchestrator whose CLI has no subagents
reads each reference and runs the gate inline. Broad read-only exploration
may be delegated the same way — to a delegate profile whose role skill is
`explorer`, or to a subagent — returning a map of paths rather than file
contents.

**No persona files.** git-paw ships no CLI-specific subagent definitions — no
vendor agents directory, no model or tool lists. Such files would be a vendor
format, and git-paw does not install into any CLI's own directories. A
persona's tool access belongs to the CLI's permission model, and its model is
the operator's cost choice. The gate procedure is the only git-paw-specific
part, and it ships as the references above, usable by any CLI.

**Self-hosted sessions run the branch's own build.** When the repository being
orchestrated is git-paw's own source, the session's broker, helpers and
rendered skills all come from whichever `git paw` is on the operator's PATH.
An installed copy older than the branch silently brings back bugs the branch
has already fixed. The orchestrator therefore confirms at bootstrap that the
session runs the build from the branch under test. If it does not, the
orchestrator asks the human to rebuild with the project's own build and
restart on it before driving any agent. Other repositories never trigger this
check.

**The baseline runs on a prepared checkout.** A `[worktree.hooks] on_create`
hook installs dependencies per agent worktree only, so the root checkout where
the baseline runs may have none. Before recording the baseline, the
orchestrator makes sure the checkout it runs the gate commands in has the
project's dependencies installed the way the project's own setup does it. A
baseline that failed for missing dependencies is fixed and re-run, never
recorded.

## Per-commit verification

The orchestrator verifies each agent's commit **as it lands**, not in batches.
When an agent publishes `agent.artifact { status: "committed" }`, the
orchestrator runs that branch's five-gate sweep promptly — independent of
whether other agents have finished. Waiting for a slower agent so several
commits can be verified "together" delays feedback to the agent that already
committed and serialises work that is meant to run in parallel; at five-to-
eight agents that idles the whole session until the slowest one finishes.

To make the trigger an explicit event rather than something the orchestrator
has to notice during a pane sweep, the broker posts a `orchestrator.verify-now`
message naming the committing branch to the orchestrator inbox on every
committed artifact. This is on by default; set
`[orchestrator] verify_on_commit_nudge = false` to suppress the nudge and rely
on the orchestrator's sweep cadence instead.

Per-branch verifications may run concurrently — each gate sweep runs against
its own branch in its own worktree, so verifying one agent never blocks
starting another's verification. The orchestrator may bound how many sweeps run
at once at its discretion. The one legitimate reason to defer a verification
is a genuine dependency (one agent's work needs another's merge in place
first), which the orchestrator states explicitly when it defers.

### Verdicts go through the helper

The verdict messages — `agent.verified`, and `agent.feedback` from `orchestrator`
— need the session's authority credential, so the orchestrator publishes them
only through the root-side `sweep.sh` verbs, which fetch it with
`git paw __authority` and send it as `X-Paw-Authority`:

```bash
.git-paw/skills/orchestrator/scripts/sweep.sh verified <agent-id> "<summary>"
.git-paw/skills/orchestrator/scripts/sweep.sh feedback-gate <agent-id> <gate> "<message>"
.git-paw/skills/orchestrator/scripts/sweep.sh conflict-ack <agent-a> <agent-b> <file> ["<note>"]
```

A raw `curl …/publish` of either message gets `403 {"error":"authority required"}`,
and so does the same verb run from inside a worktree (`__authority` refuses
there). See [Security Posture](./security-posture.md#broker-verdict-authority).

## Recovery from API stream timeouts

The orchestrator's own model stream can time out mid-sweep — most often
while it is queueing several `agent.feedback` or `agent.verified`
publishes in one iteration. Left unhandled, the natural reflex is to
fall silent and wait for the next sweep tick, which silently drops the
pending feedback: the agent that was about to hear about a regression
keeps working unaware, and you get no signal anything went wrong.

The bundled orchestrator skill teaches an explicit recovery discipline so
a transient timeout no longer loses work:

1. **Recognise the failure shape** — a mid-stream cutoff, or a
   transport / stream error in the CLI output. The phrasing is generic
   so it matches across CLI variants.
2. **Checkpoint before risky actions** — before any iteration with more
   than one intended downstream publish, the orchestrator publishes a
   single `agent.status` "checkpoint" enumerating what it is about to
   do, giving the recovery path a re-entry point.
3. **Replay the missing publishes** — on recovery the orchestrator
   re-reads its checkpoint and, for each intended target, polls
   `/messages/<target>` since the checkpoint timestamp to see which
   publishes landed, then re-publishes only the missing ones (the
   replay is idempotent, so duplicates are safe).
4. **Never assume a publish succeeded** — a returned `publish` HTTP call
   is not proof the record landed; the orchestrator confirms by polling or
   re-publishes idempotently before moving on.

Each successful recovery emits a `recovery_cycles` `agent.learning`
record, so recurrent timeouts surface in the learnings output. See the
"Stream-timeout recovery" section of the bundled
`assets/agent-skills/orchestrator/SKILL.md` skill for the full doctrine, and
[Learnings Mode](learnings.md) for how the `recovery_cycles` records are
aggregated.

## Broker-side conflict detector

Starting with v0.5.0 the broker auto-detects three failure shapes between
parallel agents and emits `agent.feedback` (and, where configured,
`agent.question`) under its own sender id, `conflict-detector`. All auto-emitted messages
begin with the `[conflict-detector]` token so the orchestrator can distinguish
detector output from human-typed feedback. The three failure shapes are:

- **Forward conflict** — two agents publish overlapping `agent.intent`
  declarations.
- **In-flight conflict** — two agents' filesystem-watched
  `modified_files` sets overlap on the same file.
- **Ownership violation** — an agent's `modified_files` include a file
  inside another agent's active intent.

See [Conflict Detection](conflict-detection.md) for the algorithm,
configuration, and escalation behaviour.

## Learnings aggregator

When `[drive.learnings] enabled = true`, the coordinated session
records deterministic friction signals (stuck durations, recovery cycles,
conflict events, permission patterns) into a markdown file you can review
after the run. The orchestrator also records *qualitative* learnings it reasons out over
the run — recurring failure shapes, doc gaps, ADR drift, scope mistakes, and
**tooling friction** with git-paw itself — publishing each through the bundled
`.git-paw/skills/orchestrator/scripts/sweep.sh learn <category> <title> <body-json>` helper (never
a raw HTTP request). It captures them opportunistically during each sweep and again in
a session-end synthesis pass. See [Learnings Mode](learnings.md) for the file
format, the category set, and how to opt in.

## When the user types in your session

The orchestrator runs in your own interactive agent session (outside tmux) —
you can type at any time while its autonomous monitoring loop is running. The orchestrator finishes the
current step (spec audit, test run), responds, then resumes the loop. User
input is a high-priority interrupt, not a replacement for the loop.

Each kind of user input maps to an existing mechanism — the orchestrator does
not invent new channels:

1. **Status question** ("how's feat-auth going?", "anything blocked?") —
   answered conversationally in the orchestrator's session using `sweep.sh status`,
   `sweep.sh inbox`, and `sweep.sh capture <agent|pane>`. **Nothing is published
   to the broker** — this is a conversation with the user, not a
   session-wide event.
2. **Directive** ("ask feat-auth to use bcrypt", "tell feat-api to skip
   the migration") — published as `agent.feedback` to the named agent
   through `sweep.sh feedback-gate` with the `[directive]` gate, plus a conversational confirmation
   to the user.
3. **Judgment-call ask** ("should we merge feat-a before feat-b?") — the
   orchestrator applies its normal escalation rules. If the user has already
   provided enough information to decide, the orchestrator answers in its
   session using its reasoning. `agent.question` only fires when the call is
   genuinely ambiguous beyond what the user just provided — typically
   when the user is asking *because they don't know either*.

The mechanisms (`sweep.sh status` / `inbox` or the MCP reads,
`sweep.sh capture`, `sweep.sh feedback-gate`, `sweep.sh tell`,
`agent.question`) are unchanged. The addition is *when
to use which* in response to user input.

## Routing through the orchestrator

The orchestrator is the single conversational surface: you work in its
session and address individual agents *through* it, rather than tab-switching
into each agent's pane. Two commands you type to the orchestrator drive this.

### `/agents` — the live inventory

Type `/agents` to the orchestrator, in its own session, and it responds with
the current inventory: one row per agent plus the orchestrator's own
`orchestrator` row once it has published a status, each coding-agent row carrying
`branch_id`, `status`, `last_seen`, `cli`, the detected `mode`, and
`pane_index`. The `orchestrator` row has no pane index — the orchestrator has no
pane (and, when the session has one, pane 0 is the dashboard):

```
branch_id     status    last_seen  cli     mode          pane
feat-auth     working   3s         claude  accept-edits  2
feat-api      blocked   90s        claude  unknown       1
orchestrator  working   1s         claude  —             —
```

The inventory is composed from broker `GET /status` (`branch_id`, `status`,
`last_seen`, `cli`) joined with the live `pane_current_path` mapping
(`pane_index`). Pane indices are **path-resolved**, never assumed from
ordering — a mid-session `git paw add`/`remove` that renumbers the grid is
reflected correctly after the next sweep. The `mode` column is best-effort
(`accept-edits`, `interactive`, or `unknown`); `unknown` is treated as the
safe case by `/tell`.

**Known limitation — underscored branches show no `pane_index`.** The join
matches an agent's `agent_id` against its worktree directory name. A branch
containing `_` (or a `.`, or upper case) keeps those characters in its
directory while its `agent_id` maps them to `-`, so the two no longer agree
and the pane goes unmatched: the agent still appears in the inventory with its
status and `last_seen`, but `pane_index` is empty and `mode` reads `unknown`.
`/tell` still reaches it — delivery falls back to the broker `agent.feedback`
path, which is the safe route it uses for `unknown` mode anyway. Only the
`send-keys` fast path and the pane-mode column are affected. Avoid `_` in
branch names if you want the pane columns populated.

The orchestrator refreshes the inventory at its sweep cadence and caches it in
memory. `/agents` and `/tell` reuse the cached snapshot while it is younger
than `[workers.tell] inventory_max_age_seconds` (default 60), re-polling
the broker only when it goes stale. The cache is not persisted — a restarted
orchestrator rebuilds it on the first command.

### `/tell <agent> <prompt>` — route a prompt

Type `/tell feat-auth rebase onto main` and the orchestrator:

1. **Validates** `feat-auth` against the inventory (the slug `feat-auth` or
   slash form `feat/auth` both work). An unknown target is **not** delivered —
   the orchestrator replies with the candidate list of available agents, e.g.
   `unknown target` `feat/ghost`​`; available agents: feat-api, feat-auth`.
2. **Chooses a delivery mode** (see below) and delivers the prompt.
3. **Acknowledges** in its own session and, when learnings mode is on, records the
   routing decision (see [Learnings](./learnings.md)).

`/tell` routes exactly the agent you name and exactly the prompt you type —
it never decides the recipient for you and never pipes your prompt into
another CLI to generate content. There is no bulk broadcast form in this
release; smart, orchestrator-decided routing is a future candidate.

### Delivery modes

`[workers.tell] mode` selects the default delivery channel:

- **`feedback`** (the default) — the prompt is published as an
  `agent.feedback` broker message and the agent consumes it on its next inbox
  poll. Safe for mixed-mode sessions: the prompt is queued and recorded, never
  raced into a running prompt.
- **`send-keys`** — the prompt is typed directly into the target's input
  with [`sweep.sh tell`](#sending-a-message-to-a-worker--sweepsh-tell), which
  verifies it was submitted. Faster, but only safe when the target is in
  accept-edits mode. When you configure `send-keys` but the target's detected
  mode is `interactive` or `unknown`, `/tell` **falls back to `feedback`** and
  prints a note so you can investigate the mode-detection drift. Because of
  this fallback, `send-keys` is best reserved for sessions where your agents
  run in accept-edits mode.

Every `/tell` is auditable: when `[drive.learnings] enabled = true`, each
invocation appends a line to a `### Orchestrator routing` section of
`.git-paw/session-learnings.md` with the timestamp, target, delivery mode, and
the prompt (truncated past 200 characters). With learnings disabled, nothing
is written.

### Proactive routing (opt-in, confirmed)

When a sweep finds an agent blocked on a question you have *already answered*
earlier in the orchestrator's session, the orchestrator may **offer** to
forward that context — it asks you a yes/no question in its own session and
waits. It never routes
on its own: no proactive `/tell` fires without your explicit `y`. Reply `n` (or
anything else) and the offer is dropped. This keeps the pattern from feeling
surveillance-y while it earns trust through dogfooding.

## opsx role gating

The bundled skills teach that `/opsx:verify` and `/opsx:archive` are
orchestrator-only, but a coding agent that ignores the prose can still archive a
change — the skill is a convention, not a guard. When the session's spec engine
is OpenSpec, git-paw closes that gap with a **post-commit role-gating guard**.

The guard watches the broker's `agent.artifact { status: "committed" }` events.
When a commit looks like an archive operation **and** the committing agent is
not the orchestrator, it reacts per `[opsx] role_gating` (see the
[configuration reference](../configuration/README.md#opsx-role-gating)):

- **`warn`** (the v0.6.0 default) — publishes an `agent.feedback` to the
  offending agent and records an `agent.learning` with category
  `permission_pattern` so the violation surfaces in learnings.
- **`block`** — the warn behaviour, plus an `agent.feedback` to the orchestrator
  requesting a revert. The orchestrator performs the revert through its
  merge-orchestration skill (confirming with the user first unless
  `[orchestrator] auto_revert = true`); git-paw never runs `git revert` itself.
- **`off`** — the guard is disabled.

**Detection heuristic.** A commit is archive activity when **either** signal
fires:

1. its subject line matches the canonical archive shape
   `chore(specs): archive <name>; sync deltas to main specs`, or
2. its diff moves files into `openspec/changes/archive/<name>/` and/or adds a
   main spec under `openspec/specs/<capability>/spec.md`.

The two-signal design is deliberately conservative — it would rather trip on
the orchestrator's own archive (which the attribution check then clears, since
`agent_id == "orchestrator"`) than miss a coding-agent archive. An unresolvable
worktree is treated as a violation.

**Reading the warning.** The feedback text names the short SHA, the offending
agent, and the trigger so you can spot a false positive at a glance:

```
opsx-role-gating: detected archive activity on commit abc1234 by agent feat-x
  (not the orchestrator).
  Reason: commit message matched the archive heuristic ("chore(specs): archive
  feat-x; sync deltas to main specs").
  /opsx:verify and /opsx:archive are orchestrator-only ...
```

If a warning is a false positive, the named reason tells you which signal fired
so you can adjust (or flip `role_gating = "off"`). The guard is **inert under
the Spec Kit, Markdown, and Superpowers engines** — those have no `/opsx:`
commands or archive paths, so the capability and its skill sections are scoped
to OpenSpec only.

> **v0.6.0 behaviour change.** `role_gating` defaults to `warn`, so sessions
> where a coding agent archives a change now see guard feedback. Set
> `role_gating = "off"` for the prior (no-guard) behaviour.

## Per-CLI setup (consent-only)

Agents call git-paw's helper scripts constantly, and under most agent CLIs
every call raises a permission prompt. The orchestrator does not make those
prompts go away: a helper call runs without one only through the agent CLI's
own permission system and the rules in its settings.

You can pre-approve git-paw's own helper calls in that CLI's allow rules with
[`git paw setup-cli <CLI> --allowlist`](cli-setup.md). It is optional and
consent-only — you run it, it prints its plan first, and `--undo` takes back
exactly what it added. Nothing in the orchestrator, the drive loop or the MCP
surface ever runs it, and it refuses to run from a linked worktree.

The embedded `cli-setup` skill carries the rules an agent must follow around
it. `git paw init` and `git paw start` export it to
`.git-paw/skills/cli-setup/SKILL.md` beside the orchestrator skill (main
checkout only), and the MCP `get_skill` tool serves it under the name
`cli-setup`. The
orchestrator skill restates the three that bind the orchestrator directly: run
the writing form only when the human asked in the current conversation, pass
`--yes` only after they approved the exact plan shown, and never run it
during an unattended run.

## Merge orchestration

Once every spec'd agent has been verified — the orchestrator published
`agent.verified` for it through `sweep.sh verified` (agents never publish it
themselves) — or the user explicitly asks for a merge, the orchestrator runs the merge
orchestration. v0.5.0 removed the Rust auto-merge loop; merging is the orchestrator's
decision, carried out with `git paw finish` from the repository root plus the bundled
helpers or MCP tools for ordering and questions — never a raw HTTP request.

**Trigger.** Either every spec'd agent has been verified (the orchestrator
published `agent.verified` for it), or
the user has explicitly requested the merge.

**Unattended runs merge without asking first.** When the session context
carries the drive-loop directive (`--unattended`), the orchestrator integrates
the batch as soon as the trigger holds — fast-forward only, unless the project
configured merge commits — without asking the human first. It holds a branch
back and escalates only on:

- a **conflict** — a branch the queue skips (its agent already got one rebase
  directive from the queue), or a dependency cycle (escalated with
  `agent.question`);
- an **exhausted correction cycle** — a branch whose correction budget ran out
  (escalated with `agent.question`);
- a **regression** — a rebased branch whose re-test fails (the queue restores
  and skips it, and sends its agent the rebase directive).

Every held-back branch is named in the final summary. In an **attended** run
the orchestrator may still confirm the merge order with you before merging.
The drive loop itself never integrates anything: merging stays the
orchestrator's (or your) decision.

**Merge order.** The orchestrator reads the broker's message log
(`sweep.sh inbox` / `sweep.sh events`, or the MCP read tools) and builds a dependency graph from `agent.blocked`
events: each event from agent X with `payload.from = Y` is an edge "X
depends on Y". The orchestrator then topologically sorts the graph: agents
with no incoming edges merge first; dependents follow.

**Integrating the ordered batch.** The orchestrator passes the branches, in
topological order, to one queue run:

```bash
git paw finish --rebase --json <agent-branch> <next-agent-branch> …
```

(or `git paw finish --verified --rebase --json` when no ordering constraint
exists). The queue integrates each branch in turn into the target — the
repository's default branch unless `--into` names another — by fast-forward.
A branch the advanced target can no longer fast-forward to is rebased by
git-paw only when it is provably disjoint: no path changed on both sides since
the merge base, a clean merge, no uncommitted change to any tracked file in
its worktree, none of its commits published, an idle agent whose surface git-paw
holds until the branch is integrated or restored, and a configured
`[orchestrator.gates] test_command`. The test command then runs in the
branch's worktree (killed after 30 minutes) and the target is fast-forwarded
to exactly the tested tip; any failure after the rebase — the rebase or test
failing, the target moving meanwhile, the fast-forward failing — returns the
branch to its pre-rebase tip, which the queue prints before it starts, and
Ctrl-C does the same before exiting 130. The test command must not edit
tracked files or commit: a branch it changed is not reset, and the queue
stops there instead of skipping it. A
branch with uncommitted work, and every other branch it cannot integrate, is
skipped untouched, and after the pass each skipped live agent receives exactly
one `agent.feedback` rebase directive naming the target's final tip. The queue
also tears down each integrated agent and publishes `agent.advanced-main`
when the default branch moved.

The exit status tells the orchestrator what happened: `0` every branch was
integrated, `3` some were skipped (the report gives each reason: overlapping
or conflicting paths, agent busy, rebase failed, tests failed after rebase),
`1` an error stopped the queue — earlier integrations stay. Every git and test
step runs bare, never piped: a pipeline's exit status is its last stage's, so
a failed step piped into `tail` would look like a success.

For each branch the report lists as integrated, the orchestrator confirms the
merge landed with `git merge-base --is-ancestor <reported-tip> refs/heads/<target>`. A failed
check means the merge did not land: it archives nothing and publishes nothing
for that branch. Only after a passing check does it archive the branch's spec
(when there is one) and re-run `test_command` if that archive step wrote to
the tracked tree; when the archive committed to the target it publishes
another `agent.advanced-main` with `sweep.sh advanced-main <merged-branch>
<summary>`, so every dependent agent learns the base moved on its next inbox
poll (see [When Main Advances](coordination.md#when-main-advances)).

**Cycle handling.** If the dependency graph has a cycle, the orchestrator
does NOT merge any branch in the cycle. Instead, it publishes
`agent.question` (through `broker.sh --agent orchestrator question`) to the human and waits for guidance before continuing.

**Final summary.** When the batch is done, the orchestrator publishes a
final `agent.status` summarising, from the queue's report, which branches were
integrated, which were skipped (and why), and any regressions encountered.

## Branch refresh (opt-in)

Over a long wave the orchestrator merges peer after peer into the default
branch while every other live worker keeps committing on the baseline it
started from, so each branch drifts further from what it will eventually
be merged into. The only *existing* recourse is worker-side and advisory —
see [*When Main Advances*](coordination.md#when-main-advances) in Agent
Coordination — which correctly tells a worker holding uncommitted work not to
auto-rebase, but means refresh only happens when a worker chooses to act.

When `[drive] branch_refresh = true` is set, the orchestrator's
[unattended drive loop](#unattended-mode---unattended) instead performs the
refresh itself, at a moment it can prove is safe: after a successful merge
(`agent.advanced-main`), for a branch that is provably idle and clean. This
is an orchestrator operation, not a worker judgment call — the two disciplines
do not conflict, because the orchestrator acts only under exactly the
condition (no uncommitted work) that makes the worker-side "do NOT
auto-rebase" rule unnecessary.

**Default off.** Rewriting a live agent's history is opt-in, permanently —
set `[drive] branch_refresh = true` to enable it. With the field
absent or `false`, post-merge behaviour is unchanged from every prior
version.

**Every live worker branch is checked after every merge**, and refreshed
only when ALL of the following hold. Any single failure leaves the branch
untouched — there is no partial or degraded attempt, and the skip is
recorded, not retried or escalated:

1. **Clean.** The worker's working tree has no uncommitted changes, per
   the broker watcher's tracked `modified_files` — never a fresh probe, so
   the orchestrator and the watcher can never disagree about what "clean"
   means.
2. **Idle.** The worker's pane is not mid-response.
3. **Claimed.** The orchestrator holds the pane's exclusive approval claim
   (the same TOCTOU guard approvals use), narrowing the race window
   between the cleanliness check and the rebase.
4. **Conflict-free.** A `git merge-tree` prediction shows the rebase would
   not conflict — checked BEFORE the rebase starts, so the worktree never
   enters an in-progress rebase state a live agent could observe. A
   prediction that proves wrong once the rebase actually runs is recovered
   with `git rebase --abort`, leaving the branch at its pre-rebase HEAD.
5. **Behind.** The branch actually has commits to pull in; an already
   current branch is left alone.

A branch that has already passed the five-gate verification and
awaits merge is never refreshed — it has been verified at its current
base, and rewriting it would silently invalidate that verification.

**Notification.** After a successful refresh the affected worker receives
`agent.feedback` tagged `[branch-refresh]` (the same bracket-tag
convention as `[conflict-detector]`) telling it HEAD moved, so it does not
keep reasoning about file contents or commit SHAs from before the
rewrite. This is deliberately NOT `agent.advanced-main` — that event means
"the base moved" and the worker-side discipline above keys off that exact
meaning; conflating it with "your own branch was rewritten" would corrupt
that discipline.
