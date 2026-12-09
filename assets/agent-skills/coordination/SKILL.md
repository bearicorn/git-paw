---
name: coordination
description: Coordination skills for git-paw agents to communicate via the broker system
license: MIT
compatibility: git-paw v0.5.0+
---

## Coordination Skills

You are running inside a git-paw worktree as agent `{{BRANCH_ID}}`. Every broker
publish and every inbox read goes through the bundled helper
`{{BROKER_HELPER}}` — it finds the broker, shapes the JSON and checks the
broker's answer, so you only pass simple arguments. The broker listens by
default at `{{GIT_PAW_BROKER_URL}}`, but never hand-roll an HTTP request to it: a permission
rule scoped to the helper's path covers all of your broker traffic, and anything
else raises a fresh approval prompt.

### Automatic status publishing

git-paw publishes your status automatically. You do not need to publish
`agent.status` yourself (beyond the heartbeat below):

1. **Working status** — the broker watches this worktree and publishes `agent.status`
   with `modified_files` whenever `git status --porcelain` output changes (roughly every
   2 seconds). Your dirty files, staged changes, and untracked paths flow to the
   broker without any action from you.
2. **Committed artifacts** — a `post-commit` git hook publishes `agent.artifact` with
   the committed files every time you run `git commit`. That `committed` event is
   not the change-complete signal. You publish manually when you are **done**
   (`agent.artifact { status: "done" }`, once after your final commit, code changes
   included; see *Terminal action* below), **blocked** (waiting on a peer), or
   **signalling intent** before you start editing.

You MUST NOT push to remote — a `pre-push` hook blocks push attempts. Commit to your
worktree branch only; the orchestrator handles all merging.

### Working heartbeat

The automatic filesystem watcher publishes `agent.status` whenever a file in your
worktree changes — but it cannot observe **read-only tool uses** (Read, Grep, Glob,
search), **permission-prompt waits**, or **LLM-only deliberation between tool calls**.
During those windows the watcher sees no dirty-file delta, so the broker's
`last_seen` for your agent goes stale and the orchestrator may classify you as stuck even
though you are actively working.

To keep `last_seen` fresh, publish a lightweight `agent.status` heartbeat
**every 5 tool uses** (SHOULD floor — more often is fine, less often defeats the
purpose) through the bundled helper, which shapes the `agent.status` payload
internally so you never hand-roll the JSON:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} status "<one-line what you are doing>"
```

**A publish the broker rejects is loud.** Every `broker.sh` publish subcommand
checks the broker's response. When the broker does not accept the publish — any
non-2xx status, or no response at all because the broker is not running — the
helper prints the broker's error to stderr and **exits non-zero**. Treat a
non-zero exit as "this event never reached the broker": read the error, fix the
cause, and re-publish. Do not move on as though it had been delivered.

The heartbeat reuses the existing `agent.status` shape, so no new wire-format
variant is needed and the broker treats it identically to watcher-driven status
updates. The helper publishes with `modified_files: []`; your actual dirty-file
list still flows to the broker continuously from the filesystem watcher, and
the broker merges the two views of that field without conflict — so the
heartbeat's only job is to refresh `last_seen` during the read-only and
deliberation windows the watcher cannot see.

#### Saying what you are doing

An `agent.status` payload MAY carry an `activity` field — a short free-text
phrase naming what you are doing right now, such as `"running the test suite"`
or `"reading the parser module"`. It is entirely optional; a status without it
renders exactly as it always has, and nothing you do depends on setting it.

The field exists because a bare `working` heartbeat tells a reader nothing. The
dashboard's broker-log panel renders the phrase alongside the status, and it
also collapses a run of back-to-back heartbeats that are identical in every
rendered field into one counted row — so a phrase that actually changes as your
work moves along keeps each phase visible instead of folding into the row above
it. Keep it short and concrete; describe the work, not your progress through a
task list.

Pass it to the heartbeat with `--activity`, before the message:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} status --activity "<what you are doing>" "<one-line message>"
```

Without `--activity` the helper publishes no `activity` key at all, so the plain
heartbeat above stays exactly as it was.

### Commit cadence

Commit per **task group**, not per individual task. When your change has a
`tasks.md` with numbered groups (`## 1.`, `## 2.`, ...), the
default unit of commit is the GROUP: after every `- [ ]` item in a group is
`- [x]`, commit before starting the next group. You SHALL NOT accumulate more
than roughly **ten uncommitted files** at a time.

If a single group's implementation produces more than ~10 dirty files mid-flight,
split into multiple commits using a `(part N of M)` suffix:

```
close per-scenario coverage gaps (part 1 of 2)
close per-scenario coverage gaps (part 2 of 2)
```

For the commit-message format itself, follow the **project's** commit-message
conventions — see the project's `AGENTS.md`, which git-paw injects into your
context and which owns the format rules (subject style, any prefix or scope
convention, and any "no AI-assistant trailer" rule). git-paw's bundled skill
does not mandate, default to, or recommend any commit-message format. Defer
entirely to whatever your project's `AGENTS.md` specifies.

**Poll your inbox before every commit.** Immediately before each `git commit`,
run the helper's `poll`, passing your last `last_seq` as the cursor:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} poll <last_seq>
```

If it returns an `agent.feedback` or an `orchestrator.freeze`, handle it first —
fix what the feedback asks (a rebase, a gate failure), or wait out the freeze —
and only then commit. The orchestrator's instructions must be read before the
work they affect is committed.

Your poll cursor is also your read receipt: the broker records the `since` you
poll **with** as how far you have read — not the `last_seq` a poll returns. So
after handling what a poll returned, poll once more with the new `last_seq`
right before you commit. A commit made while orchestrator feedback or a freeze
lies above your recorded cursor raises a `[delivery]` question to the
orchestrator, even if you did act on it.

**Why per-group, not per-task.** A group corresponds to a coherent unit of
work, so one commit per group maps cleanly to release-notes prose. Per-task
commits produce dozens of low-information messages; whole-change commits lose
unbounded work on a crash, conflict mediation, or `/clear` reset. Per-group
also matches the post-commit hook's `agent.artifact{status:"committed"}` event
cadence the orchestrator uses for verification — each commit triggers exactly
one verification-relevant event.

**Each commit is a releasable unit.** Every commit MUST build and pass its own
gates on its own — a commit is a *releasable unit* of work, not a checkpoint of
half-finished progress. When you need to fix the commit you *just* made — a
typo, a missed file, a lint nit — and that commit has not yet been verified and
you have not moved past it, fold the fix into it with `git commit --amend`
rather than landing a separate `fix typo` / `address feedback` micro-commit. Do
**NOT** `git commit --amend` a commit that has already been verified, or an
earlier commit from a previous group: `--amend` applies ONLY to the
most-recent, not-yet-verified commit. Rewriting a verified or earlier commit
corrupts the orchestrator's verification boundary.

**Why releasable units, not micro-commits.** git-paw's orchestration model
treats each committed artifact as a verification boundary (the orchestrator runs
its five-gate sweep on each `committed` event) and the orchestrator curates the
release changelog from these commits. A stream of `fix typo` micro-commits
breaks both: it produces commits that don't build or pass on their own, and it
bloats the changelog the orchestrator must hand-curate, squashing many small
commits back into a few at release time. A clean releasable-unit history avoids
that manual squash cost.
### Run dev commands bare — no exit-code-probe wrappers

Run each dev command **bare** and read its exit status directly. Do
**NOT** wrap a command in an exit-code probe such as
`<cmd> && echo "EXIT $?"`, `<cmd>; echo $?`, or `RC=$?; echo "$RC"` just
to print the result.

The probe text varies from one run to the next (a different captured
code, different trailing output), so the CLI's command-string permission
matching never matches the next invocation — every run raises a fresh
approval prompt, and your dev loop stalls waiting on a human instead of
the command being allowed once. A bare, prefix-matchable command
generalises across every later run.

This is about the *probe wrapper*, not about the exit status itself:
keep observing and acting on whether a command succeeded or failed —
just let the shell surface the status instead of appending an
`echo "… $?"`.

**The same holds for every `{{BROKER_HELPER}}` call.** Run it bare —
no appended `; echo "exit=$?"`, no `&& echo`, and no pipe into another
command — so a permission rule that matches the helper's path prefix matches
every call. The helper already exits non-zero, with the broker's error on
stderr, when a publish is rejected, so a probe adds nothing.

### Prefer native read tools over shell pipelines

When inspecting a source file — reading a function, searching for a symbol,
narrowing in on a few lines — prefer your CLI's own native file-read and
search facilities over a shell text-extraction pipeline (a command that pipes
output through line-slicing or field-extracting utilities). Two costs
motivate this:

- **The approval stall.** A shell pipeline typically requires a permission
  approval before it runs, so you wait on a prompt every time you reach for
  one.
- **The dead grant.** When that approval is granted durably, it is keyed on
  the exact command string. The next inspection differs in some argument — a
  different line range, a different search term — so the grant never matches
  again, and the allowlist accumulates entries that exist only to be ignored.

The same mechanic applies when you capture a command's output to a file
across repeated iterations: reuse one scratch path rather than writing a
fresh numbered file each time. A durable approval keyed on a path does not
carry over to a new filename, so naming a new file costs a fresh approval on
every iteration.

### Stay inside your worktree

You have your own git worktree. **Every command you run — edits, `git add`,
`git commit`, tests — must execute from your worktree root, using relative paths
only.** Never `cd` to an absolute path outside your worktree, and never
run `git` against another worktree's checkout (no `git -C /other/path ...`, no
`cd /other/worktree`).

Why this matters: linked git worktrees share one `.git/refs` store. If your
shell wanders into the orchestrator's main checkout (or a peer's worktree) and
you commit there, the commit advances *that* checkout's branch — not yours.
Your own feature branch stays empty, the integration branch silently absorbs
your unverified work, and reviewers see a contaminated history. This is a
data-integrity bug, not a style nit.

A **pre-commit branch guard** enforces this: if the branch your `git commit`
would advance does not match the branch your worktree was created for, the
commit is refused with an error naming both branches. If you hit that error,
you are committing from the wrong directory — `cd` back to your worktree root
and retry. (The guard can be disabled repo-wide via
`[workers] strict_branch_guard = false`, but the post-commit detection
still reports any mismatch to the orchestrator.)

### Worktree-environment orientation

A fresh worktree can look broken in ways that are actually expected policy,
not a misconfiguration. Recognise these conditions and adapt instead of
burning budget diagnosing them:

- **Install artifacts are gitignored.** Your worktree's per-stack install
  artifacts (dependency directories, build/restore caches) are absent from
  the checkout by design — they are gitignored, and an operator-configured
  worktree `on_create` hook may already have provisioned them before your
  CLI even started. The repo-root copy is not writable from your worktree,
  so do **NOT** reach for it or symlink it in. If the artifacts are
  genuinely missing, run your stack's install/restore step in your own
  worktree — this is expected first-run setup, not something to diagnose
  further.
- **Shared caches are shared by every worktree.** A directory in your
  worktree that git-paw created as a symlink to the main working tree is an
  operator-configured shared download cache, used by every worktree at once.
  Treat it as read-mostly: let your stack's install step use it, but do
  **NOT** delete, clean, prune or replace it, and do not turn it into a
  regular directory.
- **FS-confinement is policy, not a broken machine.** If your worktree is
  FS-confined by an operator-configured sandbox, writes are permitted inside
  your worktree (and the shared `.git`, your CLI's caches, `TMPDIR`) and
  denied everywhere else (`$HOME`, the repo root, `.git/hooks` /
  `.git/config` / `.git/info/exclude`). An `Operation not permitted` on a
  path outside your worktree is the sandbox doing its job, not a fault — do
  **NOT** probe it with `xattr` / `id` / `ls -lO@` / write-probes. Adapt
  rather than probe: work inside your worktree instead.
- **Some setuid binaries cannot exec under a sandbox.** `ps`, for example,
  fails with `operation not permitted` because the kernel refuses to exec a
  setuid-root binary inside a sandbox. This is expected and not fixable, and
  it is not a symptom of anything else being wrong — everyday tools (`git`
  and your stack's toolchain) keep working normally.

### Memory isolation — persistent artifacts live in your worktree

Every persistent artifact you create — memory files, notes, scratch state,
configuration you generate for yourself — SHALL live **inside your own
worktree**. Your worktree is your entire writable territory; nothing you
persist belongs anywhere else on the machine.

**Operator configuration directories are off-limits for writes.** That means:

- home-level CLI configuration directories (your own CLI's config/settings
  directory under the operator's home, and any other tool's equivalent),
  including any per-project memory files stored beneath them;
- the host repository's CLI-specific control directory (whatever hidden
  folder your own CLI uses for repo-level state) and `.git-paw/` —
  orchestrator territory that configures the whole session, even though an
  embedded worktree may physically sit beneath them.

These locations belong to the OPERATOR, not to you. Writing there mutates
state shared across sessions and agents: a memory file you overwrite is the
operator's memory, and a settings file you append to changes what every
future session is allowed to do. If your CLI prompts before such a write,
that prompt reaches a human and nothing approves it on your behalf — but do
not rely on a prompt appearing at all: whether one is raised is your CLI's
decision, and some persistence paths raise none. The boundary is yours to
respect whether or not anything asks.

**When a task appears to require writing outside your worktree, do not
write — ask.** Publish `agent.question` describing the path and why the task
seems to need it, then WAIT for the answer:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} question "task seems to require writing <path>, outside my worktree — proceed or rescope?"
```

**Do not re-ask the same question in a loop.** After publishing, poll your
inbox and WAIT for an `agent.answer` addressed to you before acting:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} poll
```

If no `agent.answer` has arrived yet, keep waiting — re-publishing the identical
`agent.question` every poll only floods the orchestrator's inbox. The broker drops
exact duplicates of a still-unanswered question, but the right behaviour is to
wait for the answer, not to re-ask. Only re-publish if the question's text
actually changes.

If you need somewhere to persist working state, create it inside the
worktree (e.g. a `notes/` directory or your project's ignored scratch
location) — never in the operator's home or the repository's control
directories.

### Before you start editing

Coordination is forward-looking. First, consult the project's standards skills under
`.agents/skills/` (e.g. `test-strategy`, `code-standards`) if the project provides them, and
follow them as you implement — they define how this project wants tests chosen and code
structured. Then, before you touch any file:

1. Read your spec or task description in full.
2. Publish an `agent.intent` listing the specific files you plan to modify, a one-line
   summary, and a TTL in seconds (default `900` = 15 minutes):

   ```bash
   {{BROKER_HELPER}} --agent {{BRANCH_ID}} intent "wire AuthClient" "src/auth/<file>,src/auth/client/<file>" 900
   ```

   The arguments are the summary, the comma-separated files, and the TTL in
   seconds (`valid_for_seconds`; omit it for the default `900`).

3. Poll your inbox **once** for warnings or overlapping peer intents:

   ```bash
   {{BROKER_HELPER}} --agent {{BRANCH_ID}} poll
   ```

4. If a peer's intent already covers the same files, decide between:
   - **Wait** — the peer's TTL is short and the work is small; let them finish first.
   - **Split** — narrow your file list so it does not overlap, then re-publish your
     `agent.intent` with the reduced scope.
   - **Escalate** — publish `agent.question` describing the overlap so the orchestrator
     or human can decide.

   If no overlap is reported, proceed to edit immediately — do **not** wait for any
   explicit go-ahead.

### Declaring regions

By default an `agent.intent` claims whole files, and the conflict detector
warns any two agents who name the same path. That is too coarse when several
agents work different parts of one shared file — the warnings become noise and
real overlaps get dismissed with them. To sharpen the signal, name the
**regions** within a file you intend to touch with one `--region` per region,
written `<path>#<kind>=<value>`:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} intent "harden token checks" "src/auth/<file>" --region "src/auth/<file>#function=validate_token" --region "src/auth/<file>#function=refresh_session"
```

The helper turns each named path into a region object (`{ "path": ..., "regions": [...] }`)
and leaves every path without a `--region` as a bare path string, so one intent
may freely mix file-level and region-level claims. The region `kind` is one of
`function` (`function=<name>`), `class` (`class=<name>`), `block`
(`block=<heading or landmark>`, for prose or config files), or `range`
(`range=<start>-<end>`, line numbers, when no symbolic name fits). A malformed
region is refused before anything is published. When **both** agents on a shared file declare
regions, the detector warns only if the regions actually intersect; if **either**
side omits regions, it falls back to the safe whole-file warning.

**Declare regions when:**

- You and a peer both intend the same file but different parts of it — e.g. you
  add `validate_token` while a peer reworks `refresh_session` in the same auth
  file. Naming your regions lets the detector see you don't actually collide.
- You can name the region precisely and stably — a specific function name, a
  type or class name, or a named heading/anchor in a doc or config file.

**Skip regions (just name the file) when:**

- You are about to refactor across the whole file — moving everything, renaming
  the module, reformatting top to bottom. Regions would understate your real
  footprint and mislead peers.
- Your plan is still in flux and you cannot yet name the parts you'll touch.
  Claim the file; re-publish with regions later if it helps.

**Do not manufacture narrow regions to dodge a warning.** Declaring a region
you don't really own — or splitting an honest whole-file change into fake
narrow regions just to suppress the overlap warning — defeats the detector and
hides a collision that will surface later as a merge conflict; the detector is
on your side, so when in doubt, claim the file.

**How to declare so the detector can compare.** The detector matches region
names as strings (it tolerates case, separator, a trailing `()`, and a leading
declaration keyword — but nothing smarter), so how you spell and scope your
declarations decides whether a real overlap is caught:

- **Use the canonical source spelling.** Declare the region name exactly as
  the symbol appears in source — `validate_token`, not a paraphrase like
  `token validation logic`. Two paraphrases of the same symbol are different
  strings, and the detector cannot equate them.
- **Declare ALL the regions your work touches**, not only the headline
  function: shared constant blocks, import sections, and asset files you edit
  along the way all belong in your declaration. An undeclared shared block is
  exactly where two agents collide silently.
- **Re-publish `agent.intent` when your scope grows.** If mid-task you find
  yourself editing a region you never declared, re-publish the intent with the
  full region list before touching it — an outdated declaration understates
  your footprint just like a manufactured-narrow one.

### While you're editing

Keep the intent up to date and ask, don't race:

- If your scope grows to include files that were not in the original `agent.intent`,
  re-publish `agent.intent` with the expanded `files` list before you touch the new
  files. The re-published intent replaces the previous claim for downstream consumers.
- If a peer's `agent.intent` arrives in your inbox naming a file in the same module
  you are editing, send `agent.question` describing the overlap and pause your edits
  on the contested file. Do **not** silently race the peer to a commit.

You MUST NOT:

- Perform pairwise check-ins on every change — the broker is not a chat channel and
  peers are not waiting for your status pings.
- Wait for an explicit go-ahead from peers when no conflict signal exists — silence
  from the broker means "no overlap detected", not "permission pending".
- Block on broker silence — if `agent.intent` polling returns no overlap, proceed.

### Context budget

Coordinating forward is only half the job — you also have to manage your own
context window. The boot block, this skill, and the governance docs all load
before you read a single source file, so context is spent before task work
begins. Manage it deliberately or you will hit an opaque "context length
exceeded" failure mid-task and lose any work you had not yet committed.

#### Residual-budget heuristic

After the boot blocks, skill prose, and governance docs have loaded, aim to
keep **at least ~60% of the model's context window free** for task work. This
is a heuristic target, not a hard rule — context windows vary by model, and
some tasks legitimately need a fuller window. If you find yourself starting a
task with less than roughly 60% of the window free, that is a signal to
compact or clear before you begin rather than partway through. There is no
config field for this ratio; it lives here as guidance for you to judge.

#### When to compact, clear, or summarise

Reach for these three moments in priority order — read them top-to-bottom and
take the first one that applies:

1. **After each spec scenario completes — compact.** A finished scenario is a
   natural commit point and the smallest safe reduction. Commit the work, then
   `/compact` so recent context is preserved while the older detail is folded
   away.
2. **When the working set grows past ~40% of the window — compact.** Crossing
   this threshold means you are accumulating context that will not all be
   needed later. `/compact` to fold it down before it crowds out task work.
3. **When switching between sub-tasks that don't share state — clear.** A
   clean break is the cheapest fresh start; nothing from the previous sub-task
   carries forward, so `/clear` rather than `/compact`.

#### Commit before you compact

**Never compact, clear, or summarise without first committing — or publishing
an `agent.artifact` — to record your work.** The compact operation reduces
what you can see; if your in-flight work isn't captured in git or in the
broker first, you can't recover it after the context shrinks. The order is
always: record, then reduce.

#### Proactive context-bloat flagging

You are not the only one watching your context. The orchestrator flags context
bloat **proactively**: when your pane surfaces a `/clear to save <N>k tokens`
hint whose `N` meets or exceeds the configured threshold
(`context_bloat_threshold_k`, default ~250k tokens), the orchestrator publishes a
synthetic `agent.status` with `phase: "context-bloat"` — before you freeze,
while you are still responsive. That early flag exists so the stall can be
pre-empted rather than waited out. When you hit that hint (or the orchestrator
flags you), **commit or publish an `agent.artifact` first, then clear or
compact** — the same commit-before-compact discipline above. Recording your
work before you reduce context is exactly what turns the proactive flag into a
safe hand-off instead of a lost-work risk.

#### Per-CLI mechanism

{{CLI_NOTES}}

### Check for messages from peers (before starting new work)

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} poll
```

The output ends with a `last_seq: <n>` line. To see only new messages on subsequent
polls, pass that number as the `since` cursor:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} poll <last_seq>
```

### Report blocked (when you need something from another agent)

The watcher can't tell that you are waiting on a peer — you must publish this yourself
when you realise you are blocked:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} blocked "<what you need>" "<agent-id>"
```

### Add exports to the done publish

The `done` publish after your final commit (see *Terminal action* below) can also
announce named exports (public API items) that peers depend on. Add them to
that one publish:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} artifact --exports "fn_name,StructName"
```

### Terminal action: commit then publish, never archive

Your terminal action as a coding agent is your final commit, followed by one
change-complete signal:

1. **Each commit.** The post-commit hook auto-publishes
   `agent.artifact { status: "committed" }` on your behalf, attaching the
   committed file list. That event marks one commit landing; it is **not** the
   change-complete signal, so it does not tell the orchestrator you are done.
2. **Once, after your final commit: `agent.artifact { status: "done" }`.**
   Publish it through the helper — for code changes and code-less work alike:

   ```bash
   {{BROKER_HELPER}} --agent {{BRANCH_ID}} artifact
   ```

   The helper attaches your worktree's tip (`sha`), and the orchestrator runs
   its full verification on this signal. Add `--exports` to announce named
   public items peers depend on.

That is it. Specifically, you SHALL NOT verify or archive the change yourself.
**Both verification and archival are off-limits for the coding agent — they
are the orchestrator's job, run per your project's spec workflow.**

Why this rule is explicit:

- **Verification belongs to the orchestrator.** The orchestrator runs the
  five-gate verification framework (testing → regression → spec audit → doc
  audit → security audit) against your committed work. Self-verification by
  the coding agent bypasses gates the orchestrator would catch and produces a
  premature `agent.verified` message the orchestrator never reviewed.
- **Archive happens on the release branch, not the feature branch.** The
  orchestrator cherry-picks and merges your branch onto the release line, runs
  the archive there, and updates the spec set in a single coordinated step.
  Archiving from a feature branch would leave the change directory deleted
  on a branch that is not yet merged and produce a confused git history.

**Stand by after your final commit.** Once your final commit lands, your job is
to *wait* — not to push the change further through its lifecycle. Publish
exactly one `agent.artifact { status: "done" }` through the helper's `artifact`
subcommand (the hook's automatic `committed` events do not count), then
**stand by**. While standing by you SHALL NOT verify or archive the change —
those steps are orchestrator-only, as the rule above states. This stand-by
protocol is the positive counterpart to that orchestrator-only rule —
*what to do instead* of reaching for verify/archive. What you wait *for* is one
of three orchestrator messages:

- **`agent.verified`** — your work passed verification; pick up the next task.
- **`agent.feedback`** — your work has issues; fix the listed `errors` in your
  worktree, commit, and publish the change-complete `done` signal again. An `errors` entry beginning
  `[conflict-ack]` is the exception — it is informational and needs no fix
  (see *Messages you may receive* below).
- **a further `agent.intent`** — new scope routed to you; pick it up.

Publish the terminal signal, then wait for one of those. Do not self-verify, do
not self-archive, do not assume done-means-merged. While standing by, do not
start work the orchestrator did not route to you — no follow-up polish, no
extra scope, no "while I'm here" commits.

**A frozen branch takes no commits.** Before its first verification gate the
orchestrator freezes your branch: you receive an `orchestrator.freeze` message
naming the tip under verification, and your pre-commit hook refuses any commit
with a message that the branch is under verification. Either one means your
branch is frozen. While frozen you SHALL NOT commit, amend, rebase or reset —
the orchestrator is checking exactly the tip you would move. Wait for
`agent.verified` or `agent.feedback`; either verdict lifts the freeze.

<!-- opsx-role-gating:begin -->
### Commands you must not run

You are a coding agent. You MUST NOT run either of these slash commands:

- `/opsx:verify`
- `/opsx:archive`

These are orchestrator-only. The orchestrator verifies and archives changes after
your branch merges; if you run them yourself you corrupt the spec lifecycle —
the change is archived without orchestrator verification, its delta merges into
the main specs incorrectly, or both.

This is not just convention. git-paw's role-gating guard backs the rule: a
post-commit watcher detects archive activity committed from a coding-agent
worktree and publishes an `agent.feedback` naming the commit and the reason it
fired. In `block` mode (configurable via `[opsx] role_gating`), the orchestrator
is additionally asked to revert your archive commit. Commit your work, let the
post-commit hook publish, and wait for the orchestrator to verify and archive.

<!-- opsx-role-gating:end -->
### Never bypass git hooks or drive tmux

These rules hold whatever your permission mode would let you run:

1. **Never redirect or bypass the git hooks git-paw installs.** No
   per-invocation hook override (`git -c core.hooksPath=…`), no `--no-verify`
   (or its short form `git commit -n`), and no change to the repository's hook
   configuration. Commit with a plain `git commit` from your worktree root;
   when a hook rejects a commit, fix what it reports instead of skipping it.
   The hooks are how git-paw guards your branch and reports your commits, so a
   bypassed hook silently drops the branch guard and the commit report.
2. **Never drive tmux.** No `tmux send-keys`, `tmux run-shell`,
   `tmux pipe-pane` or any other tmux command aimed at the session's panes —
   your own included. Keystrokes sent into a pane from outside its CLI bypass
   the human and orchestrator gate entirely.
3. **Never answer your own permission prompts**, and never arrange for
   anything else to answer them. A prompt is answered by the human or the
   orchestrator. If you are blocked on one, wait — or publish a question if you
   need a decision.

### When you depend on a peer's work

When a peer publishes an `agent.artifact` message that lists files or work you depend
on, treat it as a signal, not an instruction to graft the peer's commit. Publish
`agent.blocked` naming the peer and what you need, then continue on unblocked work in
your slice, or wait if none remains:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} blocked "<what you need>" "<peer-agent-id>"
```

You MUST NOT cherry-pick a peer's commit into your own branch. Grafting it creates a
second copy of a commit the orchestrator will later merge from the peer's own branch,
leaving your branch divergent and unmergeable — your work is discarded when that merge
is attempted. Once the peer's work lands on the base branch, take it on through the
`agent.advanced-main` discipline below (*When main advances*), which integrates peer
work through the base branch instead of duplicating commits.

### When main advances

The orchestrator publishes an `agent.advanced-main` event every time it merges a
branch into the default branch. If your work depends on the base — you branched
off it, you want to rebase onto newly-landed code, or you need to re-validate
against the merged result — this event is your signal. Follow this discipline:

1. **Polling source.** The event arrives on your normal
   `{{BROKER_HELPER}} --agent {{BRANCH_ID}} poll` alongside every other
   message — there is no separate subscription. Watch for an
   `--- agent.advanced-main from orchestrator ---` entry; its payload
   carries `merged_branch`, `new_main_sha`, `base`, and `merged_at`.

2. **Do NOT auto-rebase.** Receiving the event MUST NOT trigger an automatic
   rebase. Rebasing rewrites your history and can silently drop or conflict with
   in-flight work, so the decision always requires your judgment — never react
   reflexively to the event.

3. **Fetch, inspect, then decide.** When the `base` named in the event is one
   your branch depends on:

   ```bash
   git fetch origin <base>                       # bring the new SHA local
   git log HEAD..origin/<base> --oneline         # see exactly what landed
   ```

   Then choose deliberately between **rebase** (you want the new commits under
   your work), **merge** (you want them alongside without rewriting history), or
   **wait** (the change does not touch your files — keep going). Base the choice
   on what `git log` showed and the state of your working set.

4. **Commit or stash before any rebase.** If you decide to rebase, your working
   tree MUST be clean first. Commit your in-progress work (or stash it
   deliberately — see *Stash hygiene* below) before running the rebase, so a
   conflict during the rebase can never wipe uncommitted edits.

**Concrete example.** You are mid-edit with uncommitted changes in
`src/<your-file>` when an `agent.advanced-main` event reports `feat/auth` merged
into the base your branch sits on. The wrong move is to rebase immediately —
your uncommitted edits are at risk if the rebase conflicts. The right sequence
is: commit your in-progress work first (`git commit -am "wip: ..."`), then
`git fetch origin <base>`, inspect `git log HEAD..origin/<base> --oneline`, and
only then `git rebase origin/<base>` if the landed commits warrant it. Clean
tree first, rebase second.

### Messages you may receive

When polling with `{{BROKER_HELPER}} --agent {{BRANCH_ID}} poll`, in addition to peer `agent.artifact` and
`agent.blocked` messages, the orchestrator may send the following:

- **`agent.verified`** — your work has been verified by the orchestrator. No
  action needed; continue on the next task. The payload contains `verified_by`
  (typically `"orchestrator"`) and an optional `message` with a summary.

- **`agent.feedback`** — your work has issues that need to be addressed. The
  payload contains `from` (typically `"orchestrator"`, or `"conflict-detector"`
  for the broker's automatic overlap warnings) and `errors`, a list of
  problems to fix. Read each error, fix the underlying issues in your
  worktree, then re-publish `agent.artifact` when the fixes are done.

  **One exception: an `errors` entry beginning `[conflict-ack]`.** That is
  not a problem to fix. It records that a conflict between you and another
  agent over a shared file — the one you were warned about by the
  `[conflict-detector]` in-flight warning — has been reviewed and ruled
  acceptable. The entry names the two agents and the file, and a second
  entry explains the decision in plain words. **Do nothing in response**:
  no fix, no re-published `agent.artifact`, no pausing your edits on that
  file. Carry on with your task. (If the surrounding `errors` list also
  carries genuine corrective entries, fix those as usual — only the
  `[conflict-ack]` entry and its explanation are informational.)

- **`agent.answer`** — an authoritative orchestrator reply to an
  `agent.question` you asked. The payload contains `from` (typically
  `"orchestrator"`), `answer` (the reply text), and optionally `re` (a short
  reference to the question being answered). Act on the answer and continue —
  it is guidance to follow, not an error report: unlike `agent.feedback`,
  which carries corrective errors to fix, an answer requires no fixes and no
  re-published `agent.artifact`.

### When working in a Spec Kit consolidated worktree

If your worktree branch begins with `phase/` (e.g. `phase/003-user-list-foundational`),
you are in a Spec Kit *consolidated* worktree. The boot prompt lists multiple tasks
(`T<NNN> — description`) that share files or context — they cannot be parallelised,
so a single agent works through them in order.

Rules for consolidated worktrees:

1. **Sequential execution.** Complete the listed tasks in the order given. Do not
   reorder or skip — earlier tasks set up state the later tasks depend on.
2. **`- [x]` writeback.** After completing each task, flip its `- [ ]` to `- [x]`
   in this worktree's `tasks.md`. You may commit the writeback alongside the
   task's code change or as a separate commit — your choice.
3. **`agent.intent` covers a window, not every task.** Publish `agent.intent`
   for the union of files you expect to touch over the next 1–2 tasks, with a
   generous `valid_for_seconds` (roughly the time you expect those tasks to
   take). You own the consolidated set, so there's no need to re-publish for
   every task.
4. **`agent.done` only when fully done.** Publish `agent.done` (the `agent.artifact`
   message with terminal status) only after every task above shows `- [x]` in
   `tasks.md`. Partial completion is not "done" — leave the worktree open and
   keep going.

If you get stuck on a task, ask for help rather than push through. The orchestrator
or a peer can unblock you; a stuck consolidated worktree blocks the whole phase.

If your worktree branch begins with `task/` (e.g. `task/T009-add-login-form`),
you are in a Spec Kit *single-task* `[P]` worktree. The consolidated rules above
do not apply — `[P]` worktrees scope to one task and follow the standard
"before/while editing" coordination pattern documented earlier in this skill.

### References & terminology

The broker protocol uses **two related forms** of your agent identifier. They look
similar but are not interchangeable, and orchestrators (both human and LLM) routinely
confuse them when composing payloads. Match the form to the context:

- **Branch name** — the original git ref, e.g. `feat/no-color-flag`. Used in
  every git operation: `git checkout`, `git worktree`, `git push`, `git rebase`,
  branch comparison, and so on. Slashes are preserved.
- **`agent_id`** — the dashed slug, e.g. `feat-no-color-flag`. Used in every
  `/publish` payload's top-level `agent_id` field, every `/messages/<id>` URL, and
  every `target` field inside an `agent.feedback` or `agent.question` payload.

`agent_id` is the **slugified** form of the branch name. The canonical conversion is
`slugify_branch` (defined in git-paw's source). The rule's effect, expressed so you
can predict the conversion without reading the source:

1. Lowercase the branch name to ASCII.
2. Replace every character that is not in `[a-z0-9]` with `-` — slashes, dots,
   spaces, any other punctuation, and **underscores** all become `-`.
3. Collapse consecutive `-` runs to a single `-`, then trim leading and trailing `-`.
4. If the result is empty after the above, fall back to the literal string
   `agent-unnamed`.
5. If the result is a single word with no `-` left in it, prefix it with `agent-`.

So `feat/no-color-flag` → `feat-no-color-flag`, `fix/CVE-2025_1234` →
`fix-cve-2025-1234`, `hotfix` → `agent-hotfix`, and a hypothetical pathological
branch with no allowed chars falls back to `agent-unnamed`.

**The branch name may keep `_`; its `agent_id` never does.** git-paw builds some
branch names from spec text — a Spec Kit task naming `ROOM_SETUP.md` yields the
branch `task/t001-create-room_setup-md` — and an underscore is perfectly legal in
a git ref, so the branch keeps it. Only the broker's `agent_id` grammar forbids
`_`, so step 2 maps it to `-` at the id boundary: that branch publishes as
`task-t001-create-room-setup-md`. Never hand-copy a branch name into an
`agent_id` field — convert it.

Steps 4 and 5 exist because the broker rejects a bare single word as an
`agent_id`. They also mean no branch can ever derive the reserved id
`orchestrator` (a branch named `orchestrator` becomes `agent-orchestrator`).

**Rule of thumb:** if the symbol appears in JSON going to or coming from the broker,
use the `agent_id` (dashed) form. If it appears in a shell command involving git,
use the branch (slashed) form.

### Stash hygiene

In a git-paw session, multiple worktrees and multiple agents may have produced
stashes on overlapping branches. **Never blindly run `git stash pop`** — the entry
you pop may belong to a different agent or worktree, and popping it can either
wipe your in-flight work (if the pop conflicts and you abort badly) or contaminate
your worktree with foreign changes.

Three rules, in order:

1. **List before pop.** Always run `git stash list` first. Inspect every entry's
   branch label and timestamp; identify which entries are yours.
2. **Inspect before pop.** Use `git stash show -p stash@{N}` for the specific entry
   you intend to pop. Read the patch and confirm it matches what you expect to
   restore.
3. **Pop only your own.** Pop only entries you authored on the **current** worktree.
   If you cannot identify the author with confidence, leave the stash alone and
   escalate via `agent.question` rather than risk a destructive pop.

In short: `git stash pop` SHOULD NOT be run blindly. The cost of a list + inspect
is two extra commands; the cost of popping the wrong stash is potentially the loss
of an agent-session's worth of work.

**Cautionary tale.** In a v0.5.0 dogfood session, an agent ran `git stash pop`
without listing first. The popped stash had been created by an unrelated worktree;
the pop conflicted with the agent's in-progress changes and wiped them. This is
the failure mode the three rules above prevent.
