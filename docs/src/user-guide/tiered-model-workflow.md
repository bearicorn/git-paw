# Tiered-Model Workflow

A **smart orchestrator running a fleet of cheaper workers** is the workflow git-paw
is built for: one capable model supervises, and several lower-cost models do the
implementation in parallel worktrees, with little-to-no human babysitting. This
chapter is the *process* — how to set a run up so the cheap fleet actually
succeeds. For the mechanics of how the orchestrator drives the wave, see
[Coordinated mode → the loop is a pump, the orchestrator is the brain](supervisor.md#the-loop-is-a-pump-the-orchestrator-is-the-brain).

## The two roles

git-paw already gives you both halves:

- **Orchestrator** — your own agent session outside the tmux session, reading the
  context a `--coordinated` launch renders into `.git-paw/AGENTS.local.md`
  (`[orchestrator] cli` names its CLI). Its job is judgment: spawn order, answering cross-agent questions, sequencing merges,
  and deciding when a worker is unrecoverable. Give it your most capable model.
- **Worker** — an ordinary CLI in a worktree (`default_spec_cli` / `--cli`). Its job
  is execution: implement one change against a concrete task list. This is where a
  cheaper model earns its keep — *if* the task list is concrete enough (see below).

Two things make the cheap fleet viable rather than a prompt-storm: the orchestrator
[handles the judgment calls the loop can't](supervisor.md#the-loop-is-a-pump-the-orchestrator-is-the-brain)
instead of parking them in an inbox nobody reads, and the
[self-healing correction loop](supervisor.md#unattended-correction-loop) turns a
gate failure into an automatic re-engagement rather than a human hop. Both ship in
v0.14.0. What *you* bring is the two pre-steps this chapter is about: a plan, and a
definition of "verified."

### Choosing each worker's model

The model is a launch argument of the worker's CLI, so give each tier a
**worker profile** (`[profiles.<name>]`, see [Agent Profiles](agent-profiles.md))
on one CLI, each with its own `args`:

```toml
[profiles.cheap]
kind = "worker"
description = "Routine implementation on the small model"
cli = "claude"
args = "--model sonnet"

[profiles.deep]
kind = "worker"
description = "Hard tasks on the large model"
cli = "claude"
args = "--model opus"

default_profile = "cheap"
```

Then launch with `--profile cheap`, set `paw_profile: deep` in a spec's
frontmatter, or let the picker start on `default_profile`. The profile's
arguments follow the CLI's own on every launch path — start, `git paw add`,
and session recovery alike — so a recovered worker keeps its model, and the
worker keeps its CLI's operator isolation. A profile may also set its own
`approval` and a role skill. One `[clis.*]` entry per model (each with
`args`, `family = "claude"` and the same `command`) still works and is what
earlier releases needed; profiles replace those per-model shims. No wrapper
script on `PATH` is needed; see
[Provider families](../supported-clis.md#provider-families).

### Reading per-tier usage

`git paw status --json` groups usage by profile in `usage_by_profile`, so
the `cheap` workers' spend shows against the `deep` ones (each worktree also
carries its `profile`, `cli` and `usage`). With per-model `[clis.*]` shims
instead, group by `cli`. The
unattended drive loop's exit summary prints the same split (workers by CLI
id, then the orchestrator invocations it started), and a `[drive]`
`budget_max_tokens` cap stops the loop dispatching once the known total —
every token kind, cache reads included, the formula `usage_total.tokens` uses —
reaches it. A custom tier pointing at Claude Code needs `family = "claude"`
for its usage to be read. Usage a CLI cannot report reads as unknown, never as zero, and
your own session is never included; see
[Usage and the budget guardrail](supervisor.md#usage-and-the-budget-guardrail).

To watch the split live, open the [dashboard](dashboard.md) with
`git paw start --dashboard` (or `[dashboard] enabled = true`; it needs the
broker). Its usage panel shows each worker's tier (the CLI id it was launched
with) and a subtotal per tier, with fresh input, cache reads, cache writes and
output in separate columns, an orchestrator row for the drive loop's headless
invocations, and progress against `budget_max_tokens` / `budget_max_cost`. So
per-model `[clis.*]` shims such as `sonnet` and `opus` read as tiers directly.
The dashboard only displays the caps; the unattended drive loop enforces them.

## Step 1 — Plan first; planning is not a git-paw command

git-paw does not author your change set — it *executes* one. Author the plan
**before** `git paw start`, in any [supported spec format](spec-driven-launch.md):
OpenSpec (`openspec/changes/<name>/`), Spec Kit, Superpowers plan documents, or
plain Markdown-with-frontmatter. git-paw starts once those artifacts exist and turns
each into a worker session.

Because planning is the one step that most rewards a capable model, do it with your
**smart** model — a planning pass, or an `/opsx` authoring session — and only then
hand the result to the cheap fleet.

## Step 2 — Make the tasks task-level concrete (the rule that decides success)

This is the central rule of the whole workflow: **a cheaper worker executes reliably
only when the tasks artifact is concrete.** Vague tasks are where cheap models
diverge; concrete tasks are where they succeed — and an under-specified plan costs
*more* in orchestrator correction cycles than a smart worker would have cost in the
first place.

Concrete means, per task: the exact files to touch, the per-step verification
command, and an explicit acceptance criterion.

```
# Too vague — a cheap worker will guess, and guess differently each run:
- [ ] Add validation for the config

# Concrete — a cheap worker can execute it deterministically:
- [ ] In src/config/supervisor.rs, reject max_cycles = 0 at load with an
      actionable error (mirror the invalid on_exhausted handling); add a unit
      test asserting 0 fails and 1 is accepted. Verify: cargo test --lib
      config::supervisor.
```

The OpenSpec/Superpowers task shape (a checkbox list where each item names its file,
its verification, and maps back to a spec scenario) is the exemplar. If you find the
orchestrator burning correction cycles on a worker, the fix is almost always a
sharper task, not a smarter worker.

## Step 3 — Define "verified" in your `AGENTS.md`, not in git-paw

What "verified" *means* — the exact test/lint/build commands, the acceptance
criteria, the definition of done — is a **per-project convention**, so it lives in
your repo's injected instructions (`AGENTS.md` / `CLAUDE.md`), never baked into
git-paw. This is the [export-agnosticism](../architecture.md) principle: git-paw
ships only the generic five-gate *scaffold* — testing → regression → spec audit →
doc audit → security — and the orchestrator follows *your* concrete gates when it
verifies a worker's branch. Spell them out, or the orchestrator falls back to the
scaffold and guesses at your commands.

Wire the gate commands into `[orchestrator.gates]` (`test_command`, `lint_command`,
`build_command`, `doc_build_command`, `spec_validate_command`, `fmt_check_command`,
`security_audit_command`) and write the definition of done into `AGENTS.md`.
git-paw's own `AGENTS.md` — its "Change Checklist" and "Supervisor verification is a
five-gate framework" sections — is the exemplar to model yours on.

## Step 4 — Launch, and let the orchestrator drive

With the plan authored and "verified" defined:

```bash
# Attended: you watch the panes and answer the permission prompts yourself.
git paw start --specs my-change --coordinated

# Unattended: the in-process loop drives to completion, escalating every
# permission prompt to you rather than answering it.
git paw start --specs my-change --coordinated --unattended
```

Turn on the self-healing loop so a gate failure re-engages the worker automatically
instead of waiting for you:

```toml
[drive.correction]
auto_loopback = true      # re-engage a gate-failed worker's pane with the feedback
max_cycles = 5            # give up on a branch after this many verify-fix rounds
on_exhausted = "escalate" # escalate | abandon
```

### Sandboxed full-auto cheap workers

`--unattended` escalates every permission prompt to you, so a wave of cheap
workers at `auto` still waits on you for each command their CLI asks about.
To keep that wave moving, confine the workers and run them at `full-auto`:
declare the sandbox on the worker profile and set the level explicitly —
declaring a sandbox never raises the level on its own.

```toml
[workers]
approval = "full-auto"

[clis.sonnet]
command = "/home/me/bin/claude-sandboxed"   # your FS-sandbox wrapper
family = "claude"
args = "--model sonnet"
sandbox = "wrapper"
```

`git paw doctor` warns before the run if a worker CLI at `full-auto` declares
no sandbox. A sandboxed full-auto worker puts no command to you at all, and the
FS sandbox does not confine network, secret reads, branch refs in the shared
repository or pushes made with your credentials — read
[Sandboxed full-auto workers](security-posture.md#sandboxed-full-auto-workers)
before you rely on it, and see the [sandbox guide](sandbox.md#sandboxed-full-auto-workers)
for the `native` form.

From here the orchestrator answers questions, sequences merges, and re-engages
failing workers on its own; see [the correction loop](supervisor.md#unattended-correction-loop)
and [the pump-to-brain hand-off](supervisor.md#the-loop-is-a-pump-the-orchestrator-is-the-brain)
for exactly what it handles.

## Where the human still comes in

You are the **exception handler**, not the operator. A human is re-engaged only for
what the orchestrator genuinely cannot decide, plus two structural cases: the
heartbeat exit after ~25 minutes without progress, and a run with **no orchestrator session at all** (a pure
`--unattended` run nobody orchestrates leaves every judgment call as a broker review
item for you, exactly as it did before). Everything the fleet can resolve — safe approvals, cross-agent
questions, verify-fix cycles, merge sequencing — resolves without you.
