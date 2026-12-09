# Session Lifecycle

This chapter covers what `git paw start` does to your worktrees on each
launch (or relaunch), and how to control its behaviour when the defaults
don't fit.

## Reattaching instead of forking

Before creating anything, `git paw start` looks up whether the current
repository already has a live session (matched by repository path, not by
project/session name) and reattaches to it instead of launching a fresh
one. This applies uniformly whether the session is a bare launch or a
coordinated-mode one (`default_mode = "coordinated"` in config, or
`--coordinated`) — a coordinated-by-default repo's plain `git paw start` still
goes through the same guard before it ever reaches the orchestrator
auto-start flow.

- **Interactively**, it attaches your terminal to the existing session —
  identical to running `git paw attach`.
- **Non-interactively** (no TTY — a script, a cron job, an automated
  scanner), there is nothing to attach to. Rather than silently printing a
  hint and exiting successfully — which an automated caller could mistake
  for "a fresh session was launched" — `start` refuses with an actionable
  error naming the live session and how to attach to it.

The `-N` suffix (`paw-<project>-2`, `-3`, ...) is reserved for genuinely
**distinct** repositories that happen to share a project name (their
directory basename); it is never applied as a result of re-running `start`
against a repository that already has a session running.

## Rebase on start

Every `git paw start` rebases each existing agent branch onto the
repository's default branch (whatever `origin/HEAD` tracks — typically
`main`) **before** opening or reopening that branch's worktree. This
keeps agents starting from current `main`, which matters when the
orchestrator (you) advances `main` while agents are still working on their
branches.

Why this is the default:

- A coordinated session typically lands commits on `main` while one or
  more agents are running on `feat/*` branches. Without rebasing on
  start, every subsequent agent commit chains from the stale baseline,
  forcing a per-branch rebase at merge time.
- The rebase is cheap when there's nothing to do: `git rebase` exits
  zero with no rewrite when the branch is already up to date.
- The branch ref is updated even in the resume case — `git paw start`
  on a session whose worktrees already exist on disk picks up the new
  `main` commits transparently.

Rebases that **don't** happen:

- A brand-new branch (one git-paw creates via `git worktree add -b`
  during this launch) is not rebased. It's already at the current
  default-branch tip by construction.
- `git paw add --no-rebase` attaches an existing branch at its current
  HEAD, with the same meaning as `start --no-rebase`.
- No launch path ever rebases over uncommitted work. `git paw start`
  (plain, `--coordinated` and spec-driven), `git paw add` and the MCP
  `start_session` tool first check the worktree that holds the branch.
  If it has uncommitted changes (anything besides git-paw's own
  `.git-paw/` files), or git cannot report its status, the rebase is
  skipped: the branch launches on its current HEAD, the changes are left
  untouched (nothing is stashed, committed or reset), and one notice
  naming the branch and `--no-rebase` goes to stderr. `start_session`
  returns the notice in `warnings`, without the `--no-rebase` hint the
  tool does not accept. A clean worktree is still rebased.

### The rebase never touches the main checkout

Every creation-time rebase runs inside the branch's own worktree. A branch
that no worktree holds gets its worktree first and is rebased there, so
uncommitted work in the main checkout (modified or untracked files) never
blocks the rebase, and the main checkout's branch, HEAD and files are never
changed. If that rebase fails, the new worktree is removed again and the
launch fails as described under [Rebase conflicts](#rebase-conflicts).

A branch you have checked out in the main checkout itself cannot also get a
worktree, so the launch stops with an error asking you to switch the main
checkout to another branch first. A worktree with a rebase stopped part-way
in it (for example at an `edit` step) is reused as it is: git-paw neither
starts a new rebase there nor aborts yours, and the notice says a rebase is
already in progress.

### Resolving the default branch without `origin/HEAD`

The rebase target is resolved by a single resolver shared by every launch
path (`start`, `add`, and the rebase step itself), so `start` and a later
resume can never disagree on which branch is "the default". It prefers
`refs/remotes/origin/HEAD` (whatever your remote's default branch is —
typically `main`); when that isn't set (a repository with local-only
commits and no remote, or a remote whose HEAD was never configured), it
falls back deterministically instead of aborting:

1. A local `main` branch, if one exists.
2. Otherwise a local `master` branch, if one exists.
3. Otherwise the currently checked-out branch.

This means a fresh launch and every subsequent resume resolve to the same
default branch and neither aborts for a reason the other didn't hit —
push the default branch to `origin` and run `git remote set-head origin
<branch>` if you'd rather pin it explicitly than rely on the fallback.

## Opting out: `--no-rebase`

Pass `--no-rebase` when you want the pre-v0.6 behaviour — agent branches
opened at their current SHA with no rebase attempt:

```bash
git paw start --no-rebase
git paw start --no-rebase --cli claude --branches feat/auth,feat/api
git paw start --no-rebase --coordinated   # combines with other flags
```

Use cases:

- You are deliberately working against a stale baseline (e.g. an agent
  is reproducing a bug on a specific historical commit).
- An external tool has pinned a pre-rebase SHA on the agent branch and
  rewriting history would break it.
- You're scripting against the pre-v0.6 launch contract and don't want
  the new default behaviour.

## Rebase conflicts

If the rebase hits a conflict — typically because both `main` and the
agent branch modified the same line of the same file — `git paw start`:

1. Runs `git rebase --abort` on the affected branch.
2. Leaves the branch at its pre-rebase HEAD (no half-rebased state
   survives).
3. Exits with an error like
   `Error: rebase onto main failed: <git's stderr listing the
   conflicting files>`.

When you see this error:

1. `cd` into the affected agent's worktree (by default at
   `.git-paw/worktrees/<branch-slug>/`; `../<project>-<branch-slug>/` with
   `worktree_placement = "sibling"`).
2. Inspect the conflicting files git named in the error.
3. Either reconcile manually (e.g. `git rebase main` followed by
   resolving conflicts and `git rebase --continue`), or decide the
   change should land via a merge commit instead.
4. Once the branch is in a clean state, rerun `git paw start` (with or
   without `--no-rebase` depending on what you decided).

The conflict-abort path is intentional and not configurable — leaving a
branch half-rebased poisons every subsequent git operation against it,
which is far worse for the agent in that pane than a clean error at
launch time.

## What rebase does NOT do

- It does not `git fetch` or `git pull` for `main`. The rebase target
  is whatever `origin/HEAD` tracks **locally**; the user owns the
  remote-sync decision.
- It does not leave a surviving worktree's files behind its branch.
  The rebase runs inside the worktree that has the branch checked out,
  so on resume that worktree's files move with the rebased HEAD. A
  worktree with uncommitted changes is not rebased at all (see above);
  any other refusal from git fails like a conflict.
- It does not rebase one agent branch onto another agent branch. Only
  `feat/<change>` onto the repository's default branch.
- It does not loop or retry on failure. One attempt, abort on
  conflict, surface the error.

## Resume vs. fresh launch

The rebase step runs in both flows:

- **Fresh launch**: branch exists locally, no worktree yet. Branch is
  rebased onto `main`, then the worktree is created at the rebased
  SHA.
- **Resume** (worktree already on disk from a prior session): branch
  is rebased in the existing worktree, the existence check confirms
  the worktree is registered for that branch, and `git paw start`
  returns success with the worktree's branch ref now pointing at the
  rebased HEAD.

If you're debugging a launch and want to know whether the rebase
modified anything, `git rev-parse <branch>` from the main repo before
and after `git paw start` will show the SHA change (or lack thereof).

## The broker host

When the broker is enabled, every launch path — `git paw start`, the
spec-driven launch, the coordinated launch, cold recovery and resume from
pause — runs the broker in its own process, `git paw __broker`, in a
detached tmux window named `broker`. The window sits outside the pane grid,
so pane numbering is unchanged; switch to it to see the host's output.

A launch opens the session, starts the host, and waits up to 10 seconds for
it to answer before it registers the agents with it, saves the session, or
sends any boot prompt. If the host exits or never answers — most often
because another process holds the broker port — the launch fails with an
error naming the port and saves no session, so nothing half-launched is
recorded. A [dashboard](dashboard.md), when the session has one, is a client
of the host: it shows **⚠ broker unreachable** while the host is down and
reconnects on its own.

`git paw pause` closes the `broker` window (a dashboard pane stays);
`git paw stop` ends the whole session, host included. Both flush the
session's broker log on the way out.

## Pane layout with and without a dashboard

The dashboard is opt-in: a session gets one only when it runs the broker and
either `[dashboard] enabled = true` is set or `git paw start --dashboard` is
passed. The layout follows from that, in every mode (bare, spec-driven and
coordinated):

- **With a dashboard**, pane 0 is the dashboard, a full-width top row taking
  half the window height, and the coding agents fill the agent grid below it
  from pane 1.
- **Without a dashboard** (the default), there is no top row: the coding
  agents start at pane 0 and the agent grid uses the whole window. That is
  also the layout of a broker session without a dashboard, because the broker
  host runs in the detached `broker` window, never in a grid pane.

`git paw status` names each agent's pane, so you never have to work out the
offset yourself.

**A session keeps the dashboard it was started with.** The session file
records the dashboard pane (`dashboard_pane`) only when the launch created
one. Recovery of a stopped or stale session and restart from `git paw pause`
rebuild exactly what the session recorded, not what the current
`[dashboard] enabled` or `--dashboard` would select: a session started without
a dashboard never gains one, and a session started with one gets it back
(restart from pause re-creates it only when no dashboard pane is still
running). To change it, start a new session. A session saved by a git-paw
release from before this record existed is treated as having a dashboard when
it recorded a broker, as it did then.

## Cold recovery resumes worker context

When `git paw start` recovers a stopped session — including a paused
session whose tmux server died, and a session still up in tmux whose
every agent pane has dropped back to a bare shell (crashed CLIs) — a
CLI that supports it is relaunched with its prior conversation context
restored instead of starting cold. See [Per-CLI cold resume](pause.md#per-cli-cold-resume)
for the mechanism (session-id assignment at launch, resume on
recovery) and which CLIs it covers today.

A session whose panes dropped back to a bare shell reports `🟡 stopped`
with `Tmux: running`, never `🔴 stale` — its tmux session is still there,
so `git paw purge --stale` leaves it alone and `start` is the remedy.

### Resume or start fresh

A recorded session id can name a conversation that never began: if the
session was stopped before a worker's first turn, its CLI never created one,
and resuming it fails ("No conversation found"). So recovery decides per
worker:

1. **Ask the CLI.** A CLI family that keeps its own records answers whether
   the conversation exists. Claude Code does: its transcript file under the
   Claude config directory. Present means resume; absent means start fresh,
   unless git-paw knows it submitted the worker's first prompt — then the
   conversation may simply live in a config directory git-paw does not search,
   so it resumes.
2. **Fall back on git-paw's marker.** For a CLI that cannot tell, git-paw
   records whether it submitted the worker's first prompt. A worker whose first
   prompt never went in starts fresh; any other worker resumes, as before.

A recorded session id that is not a plain id (letters, digits and `-`) is
never resumed: the session file may have been edited, and the id would be
typed into the pane.

A worker that starts fresh gets a **new** session id, recorded in place of the
old one. A resume that fails anyway — the CLI exits and leaves a bare shell —
is caught by the readiness check and relaunched once, fresh, with a new id and
a warning naming the branch.

### What a recovered worker is sent

Once its pane is ready, each recovered worker gets one message, so nobody has
to type into the panes:

- **A resumed worker** gets a short resume message: the session was
  restarted, its last turn may have been cut off, re-read the assignment and
  carry on. Reword it with `[workers] resume_message`, or turn it off with
  `[workers] resume_nudge = false`.
- **A worker started fresh** has no context, so it gets its launch prompt
  instead: a prompt held for it by `git paw add`, or else the boot block, its
  spec's task and the worktree rule, as at launch. In a bare session, a worker
  with no spec gets what a plain `git paw start` gives it: the boot block and
  the worktree rule pre-filled, for you to add the task and submit.

A pane git-paw cannot find, that stays at a dialog it cannot answer, or whose
CLI keeps exiting to a bare shell gets nothing and is named in one warning; `start` still succeeds, and a launch
prompt it did not deliver stays held for the next `git paw start`. This runs
for `git paw start` and `git paw start --unattended` recovery. Restarting a
paused session or reattaching to a running one sends nothing, because those
CLIs never stopped.

### After the computer sleeps

In an **unattended** session the drive loop notices a sleep: each tick it
compares wall-clock time with a clock that stops while the computer sleeps,
and a gap over `[drive] wake_gap_seconds` (default 120; `0` turns this off)
is a sleep. A wall-clock jump forward of more than that gap (a manual clock
change, a large time-sync correction) also counts as one; the cost is one
round of wake messages. It prints `host woke after <length>`, then:

- relaunches a worker whose CLI exited, under the rules above — only when the
  pane shows a shell prompt and nothing of the CLI, checked again just before
  typing, so a live CLI is never typed over;
- sends an idle worker a short wake message (off with
  `[workers] resume_nudge = false`);
- leaves a busy worker alone and names it, with the sleep length, in one
  escalation to the orchestrator. A command hung by the sleep looks busy, so
  the orchestrator decides whether to interrupt it.

An **attended** session has no git-paw process watching it, so after a sleep
check the panes yourself and tell any worker that stopped to continue.

## Crash recovery: tmux died → `git paw start`

A receipt that still claims **active** after its tmux session vanished
(a crash, or a machine sleep that tore the tmux server down) is reported
by `git paw status` as `🔴 stale`. Run `git paw start`: it recovers the
session exactly as it recovers a stopped one — the panes are rebuilt on the
recorded worktrees, each agent is relaunched (resuming its conversation where
its CLI supports it), and the broker host is restarted. Nothing is removed:
every worktree, its uncommitted changes, every branch and the receipt stay.
Like any other recovery, it then prints the [resume summary](#the-resume-summary).

```
notice: session 'paw-x' was active but its tmux session no longer exists (last seen <time>);
        recovering it on its existing worktrees
```

A launch selection given with that `start` is not applied; use `git paw add`
for new branches. `git paw start --unattended` recovers the session the same
way and then drives it.

To discard a stale session instead of recovering it:

- `git paw purge` — lists every worktree with uncommitted changes and asks
  first (the answer defaults to no);
- `git paw purge --stale` — never asks, so it skips any stale session with
  uncommitted work and says so; add `--force` to purge those too.

A session stopped with `git paw stop` is never stale, so `purge --stale` leaves
it alone. Once `git paw remove` has emptied it, `git paw forget` drops its
record without touching worktrees or branches.

### Crash recovery: `git paw doctor --fix`, then `git paw start`

If the terminal was killed or the machine crashed and you want the session
**back** rather than discarded, repair the record first:

```bash
git paw doctor --fix   # marks the dead session stopped; worktrees and branches stay
git paw start          # recovers it: one pane per recorded worktree, CLIs resumed
```

`doctor --fix` changes only git-paw's own records: it marks the session
`stopped`, so `start` takes the recovery path above instead of purging it. It
deletes no worktree or branch and starts no process. See
[Repairing session state](doctor.md#repairing-session-state-with---fix).

`git paw purge --stale` is the opposite choice: it **discards** the stale
session — its worktrees and the branches git-paw created — so the next `start`
launches fresh. Use it when you do not want the old session's work in progress
back.

## The resume summary

Whenever `git paw start` brings an existing session back — restarting a
paused session, recovering a stopped one, or reattaching to one that is
still running — it prints a summary before attaching, with one line per
coding agent:

```text
Resume summary:
  feat/auth    claude  resumes session 3f2c1a90-…  2 uncommitted, 3 ahead, 4 files changed +120 -8
  feat/search  codex   starts fresh  0 uncommitted, 0 ahead, 0 files changed +0 -0
  feat/old     claude  starts fresh  worktree missing — run `git paw doctor`
```

Each line gives:

- the **branch** and the **CLI**;
- **how the agent comes back**: `resumes session <id>` when recovery
  relaunches it with its recorded CLI session id, `starts fresh` when it is
  relaunched without it (no id was recorded, the CLI has no resume template,
  the conversation does not exist, or the resume exited and fell back; see
  [Resume or start fresh](#resume-or-start-fresh)), and `running` when the agent never stopped (a paused restart or
  a reattach). The mode is the same decision recovery uses to build the
  agent's launch command, so the summary never disagrees with what runs;
- **the work in its worktree**: uncommitted files (git-paw's own managed
  files left out), commits on the branch that are not on the default branch,
  and files changed, insertions and deletions of the branch against its merge
  base with the default branch — the branch's own work, not upstream drift.

A worktree directory that no longer exists is flagged on its line, pointing
at `git paw doctor`; the summary only reports it and changes nothing. A git
check that fails shows `?` for that field and never fails the start.

The summary goes to stdout, so it stays in the scrollback after you detach.
When `start` is not run from an interactive terminal it is printed before
the `Attach with:` hint. A non-interactive `start` against a session that is
still running refuses (see
[Reattaching instead of forking](#reattaching-instead-of-forking)) and prints
no summary, and a fresh launch prints none either.

## Adding and removing branches mid-session

Before v0.6.0 the branch set was frozen at `git paw start` time: changing
it meant `stop`/`purge` + re-`start`, which destroyed every agent's
in-flight conversation. `git paw add` and `git paw remove` edit a running
coordinated session's branch set in place — the other agents keep working
undisturbed.

### `git paw add` — hot-attach an agent

```bash
git paw add feat/new-thing              # attach a worktree + pane, session's default CLI
git paw add feat/api --cli codex        # choose the CLI for the new pane
git paw add --from-spec add-export      # derive branch + CLI from a discovered spec
git paw add feat/api --no-rebase        # attach an existing branch without rebasing it
```

What it does:

1. Resolves the branch and CLI — from the positional argument, or (with
   `--from-spec`) from a spec discovered in the configured `[specs]` format
   — OpenSpec, Markdown, Spec Kit, or Superpowers (same resolution as
   `git paw start --specs NAME`). An unknown spec name errors with the
   discovered candidate list; an unknown `--cli` errors with the detected
   CLI ids — and in both cases nothing is created.
2. Refuses — **before** touching anything — a branch whose broker `agent_id`
   is already taken by an agent in the session. The id is the slugified
   branch name, so two different branches can map to one id: adding `feat-x`
   to a session already running `feat/x` fails naming both branches and the
   shared id `feat-x`, because the two agents would share one inbox. Rename
   the branch so the ids differ. (Only when the broker is enabled; with it
   off, nothing addresses agents by id.)
3. Enforces the session's agent cap **before** touching anything. The cap
   is the one recorded at launch (`--max-agents`, else `[layout]
   max_agents`, else 25), not the current config. Adding past it fails with
   the same cap message `start` uses.
4. Creates the worktree (same naming and idempotent-create behaviour as
   `start`; re-adding an existing worktree reuses it). An existing branch
   is rebased onto the default branch inside its own worktree unless you
   pass `--no-rebase` or that worktree has uncommitted changes (see
   [Rebase on start](#rebase-on-start)); a failed rebase stops `add` before
   any pane is created, with an error naming `--no-rebase`. It then attaches the
   agent through the **same** boot pipeline a start-time agent uses — the
   broker boot block, the sidecar spec body (`.git-paw/AGENTS.local.md`), and
   the initial prompt are byte-identical.
5. Re-tiles the agent grid to the layout a `start` of that many agents
   would have produced. Existing panes keep their indices, so any
   in-flight `send-keys` targeting (orchestrator sweeps) still lands on the
   right pane; the new pane gets the next index. The re-tile preserves
   **every** other agent's pane — no existing agent loses its pane — and
   each agent row is rebalanced to equal width, so the added grid matches a
   start-time grid of the same count in both pane count and pane widths.
   After the re-tile, git-paw reconciles the session JSON against the live
   panes and warns if any agent has no live pane (a JSON↔tmux desync), so it
   is visible and recoverable rather than silent.
6. Registers the branch in the session so subsequent `status`, `stop`,
   `purge`, and `pause` include it.

The new agent's boot block is injected only once its CLI reaches an
interactive ready state (the launch-readiness gate), not after a blind
fixed sleep — the same protection `git paw start` applies.

The orchestrator is **not** signalled directly. The new agent
auto-registers with the broker (filesystem watcher + its own boot-block
heartbeat) and the orchestrator discovers it on its next sweep — no
restart, at most one sweep-interval of latency.

**Paused sessions:** if the session is paused when you `add`, the new
pane is created but its prompt is held unsubmitted — the agent stays
paused with the rest of the session and begins on the next
`git paw start`.

**Swapping a worker's CLI:** keep the worktree on `remove`, then `add` the
branch back with the other CLI:

```bash
git paw remove feat/api --keep-worktree
git paw add feat/api --cli codex --no-rebase
```

The worker's uncommitted changes and commits stay as they were.
`--no-rebase` also keeps it on its current base mid-task; without the flag
a clean worktree is rebased onto the default branch, while one with
uncommitted changes is attached as is, with a notice.

### `git paw remove` — detach a single agent

```bash
git paw remove feat/done-thing          # close pane, remove worktree, drop from session
git paw remove feat/wip --force         # remove even with uncommitted changes
git paw remove feat/keep --keep-worktree  # detach pane only; leave worktree + branch on disk
```

What it does:

1. Locates the agent by branch (errors with the live-agent list if it
   isn't in the session).
2. **Uncommitted-work safety:** refuses to delete a worktree with
   uncommitted changes, listing the changed files, unless you pass
   `--force`. This mirrors `git worktree remove`'s own safety.
   `--keep-worktree` skips the check entirely (nothing is deleted).
3. Kills the agent's pane and re-tiles the grid for the smaller agent
   count so it re-flows without leaving a hole. The target pane is
   resolved by mapping the removed branch's worktree to a live pane via
   `pane_current_path` and killed by its tmux pane id — **regardless of the
   process running in it** (a bare shell from a failed/never-started CLI, a
   CLI, or anything else). Killing by resolved pane id (not by a position
   computed from the session JSON) guarantees only the removed agent's pane
   is closed and never a different agent's pane, even if a stale orphan pane
   has shifted the grid. The re-tile preserves every other agent's pane and
   rebalances each row to equal width. The branch→pane mapping for the
   survivors is re-derived from `pane_current_path` on the orchestrator's next
   sweep, so a mid-grid removal is safe.
4. Removes the worktree (reusing `git paw purge`'s per-worktree teardown)
   unless `--keep-worktree`, then drops the branch from the session.
5. **Branch safety:** deletes the branch only when git-paw created it
   **and** its tip is an ancestor of the default branch or of the branch
   it was created from, printing `Deleted branch <name> (was <sha>)`. A
   branch that existed before the session is never deleted. A created
   branch carrying commits in neither — or one whose merge state cannot
   be determined — is kept after its worktree is gone, and is reported
   with its tip and how to pick the work back up or throw it away:

   ```
   Kept branch feat/wip at 9f8e7d6 (3 commit(s) not in main)
     resume it with: git worktree add '/path/to/worktree' feat/wip
     discard it with: git branch -D feat/wip
   ```

   The discard command is `git branch -d` when git would accept the safe
   delete, `-D` when only the forced form would work.

   `--force` relaxes the uncommitted-work check only; it never deletes a
   branch with unmerged commits.

   A `Kept branch` line is also a signal. If it names a branch you believed
   merged, its tip is not on the branch the line names (`… not in <branch>`:
   the branch it was created from, or the default branch): the merge did not
   land, or the worker committed after it. A line saying the merge state could
   not be determined is no proof of a merge either. Check before you archive
   or announce anything for that branch.

`git paw remove orchestrator` (and its deprecated spelling
`git paw remove supervisor`) is refused before anything is touched — the
orchestrator is the repository-root session, not a pane; to end the whole
session use `git paw stop` (or `git paw purge`). Removing an agent whose pane
is the last one in a running session's grid — a session with no dashboard
pane — is refused the same way, before anything is touched: closing that pane
would end the session, or leave only the broker's window with no grid to add
agents to. End the session with
`git paw stop` (keeps worktrees) or `git paw purge` (also removes them). The orchestrator notices a removed
agent passively: its heartbeat stops, and the orchestrator drops it from
its coordination scope on the next `/status` poll.

### `git paw finish` — integrate and tear down

Without an orchestrator, the manual loop is `init → start → work → finish`.
When an agent's work is committed, `finish` lands it and ends the agent in
one step, from the main working tree:

```bash
git paw finish feat/done-thing                    # fast-forward the default branch, then tear down
git paw finish feat/done-thing --into pr/export   # move the work onto a fresh branch instead
git paw finish feat/done-thing --merge-commit     # merge commit when a fast-forward is not possible
```

What it does:

1. **Refuses unclean work:** the branch's worktree must be committed (git-paw's
   own managed files excepted, as for `remove`) and on the branch — a
   worktree mid-rebase is refused. There is no `--force`.
2. **Integrates** into `--into` or the default branch. Fast-forward only by
   default; a target with commits the branch lacks is refused with exit
   code 3 and nothing changes — rebase the branch and run `finish` again, or
   choose merge commits with `--merge-commit` or
   [`[finish] strategy`](../configuration/README.md#finish). When the target is
   checked out (usually at the repository root) the merge runs there, so
   that checkout must have no uncommitted changes to tracked files; finish
   never switches a checkout or pushes.
3. **Tears the agent down** exactly as `remove` does — pane, `on_remove`,
   worktree, session entry — deleting the branch only when git-paw created it
   and the target now contains it. A stopped session's agent is accepted;
   it simply has no pane to close.
4. **Announces** a moved default branch with `agent.advanced-main` when the
   session's broker is running, so other agents' branch refresh reacts.

See [`git paw finish`](../cli-reference.md#git-paw-finish) for every rule and
the `--json` document.

#### Merging a wave

When several agents finish together, pass their branches to one `finish` in
the order they should land — a queue:

```bash
git paw finish --rebase feat/a feat/b feat/c   # in this order
git paw finish --verified --rebase             # every verified agent, in session order
```

Each branch lands against the target as the branches before it left it, so
the second one usually can no longer fast-forward. With `--rebase`, git-paw
rebases such a branch itself — but only when it is provably disjoint (no file
changed on both sides since they split, no uncommitted changes, none of its
commits pushed,
an idle agent) and `[orchestrator.gates] test_command` is set; the tests then
run in its worktree and it lands only when they pass. If anything goes wrong
after the rebase — the tests fail, the target moves meanwhile, the merge
fails, or you press Ctrl-C — the branch is put back exactly where it was (the
queue prints that tip first, in case the run is killed outright). Keep the
test command from editing tracked files or committing: a branch it changed
cannot be put back safely, so the queue stops there instead of skipping it. A branch with uncommitted work, or one
that cannot be rebased safely, is skipped untouched, and once the queue is
done its agent gets one message asking it to rebase onto the target's final
tip. The queue prints one line per branch and exits `0` when everything
landed, `3` when something was skipped, and `1` when an error stopped it
(what already landed stays).

### Refilling an emptied session

Removing the **last** agent of a session with a dashboard leaves the session
running: its dashboard and broker keep serving, and `git paw status` keeps it `🟢 active` (an empty
session is not one whose agents exited). Refill it with `git paw add`:

```bash
git paw remove feat/a      # the last agent
git paw add feat/b         # attaches to the same running session
```

A session without a dashboard has no other pane to keep its grid open, so `remove` refuses
its last agent (see `git paw remove` above): add the next agent first, then
remove the old one.

`git paw start` with a launch selection (`--branches`, `--specs`,
`--from-all-specs`) never silently drops that selection on a session that
records no agents:

- a **running** (or paused) empty session is left untouched and the command
  fails with a pointer to `git paw add`;
- a **stopped** empty session has nothing to recover, so it is discarded and
  a fresh session launches the selection (`Session '<name>' had no agents;
  replacing it with the selection...`).

So a stopped empty session needs no `git paw purge`: `git paw start --specs …`
(or `--branches`, `--from-all-specs`) replaces it. That helps when an agent's
own permission check refuses `git paw purge --force`, a destructive command it
is right to be wary of.

When no new wave follows, end the session without `purge`: run `git paw stop`,
then `git paw remove <branch>` for each agent, then `git paw forget`. `git paw
forget` drops a stopped session that records no agents and keeps every
worktree and branch; it refuses a running session (naming `git paw stop`) and
one that still records agents (naming `git paw remove <branch>` for each).

Without a selection flag, or on a session that still has agents, `start`
behaves as before: it reattaches, restarts or recovers. When it does that
despite a selection flag, it says so in one line (`notice: session '<name>'
already has agents, so the launch selection was not applied — add agents with
git paw add ...`) rather than dropping the flag silently. `--unattended` binds
a drive loop to the session as it stands and prints the same notice when given
a selection. Through the MCP server's `start_session`, the notice and the
empty-session refusal come without the `git paw add` hint, since an MCP client
has no terminal to run it in.

> **Scope:** `add` / `remove` operate on **every** live session — bare,
> spec-driven and coordinated-mode alike. Every session git-paw builds uses
> the agent grid, which is the layout that can be re-tiled incrementally for
> a new agent count, so dynamic branch attachment no longer depends on the
> session's mode. One branch per invocation; bulk add/remove and configurable
> layouts are tracked for a later release.
>
> **One exception — a session started by an earlier git-paw.** Bare sessions
> used to be laid out with tmux's whole-window tiled layout, which cannot be
> re-tiled while the session runs (re-tiling it would move every running pane
> under you). `add` and `remove` refuse such a session before touching
> anything, with an error naming the tiled layout. The fix is one restart:
>
> ```bash
> git paw stop     # or detach and let the session go stale
> git paw start    # rebuilds the window in the agent grid layout
> ```
>
> Recovery rebuilds the window as a grid and records it, so after that
> restart `add` and `remove` work on the session normally. Sessions started
> by this version are already grids and are never refused.
