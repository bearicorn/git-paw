# Spec-Driven Launch

The `--from-all-specs` and `--specs` flags let you define branches, CLI assignments, and prompts in spec files instead of using interactive selection. git-paw reads spec files from a configured directory, creates worktrees for each pending spec, and launches AI CLIs with the spec content injected into each worktree's gitignored `.git-paw/AGENTS.local.md` sidecar (the tracked `AGENTS.md` is left untouched).

## Quick Example

```bash
# Initialize repo config (creates .git-paw/config.toml)
git paw init

# Add spec files to your specs/ directory, then launch every discovered spec
git paw start --from-all-specs

# Narrow to specific specs without editing config
git paw start --specs add-auth,fix-session

# Open a multi-select picker (requires an interactive terminal)
git paw start --specs
```

## Picking specs at launch time

You have three ways to control which specs are launched:

- **`--from-all-specs`** — launches every discovered spec across the configured backend.
- **`--specs NAME[,NAME...]`** — comma-separated list of spec names. Mirrors the existing `--branches feat/a,feat/b` syntax. Unknown names exit with the discovered-set listed as candidates so you can correct quickly.
- **`--specs`** (bare, no values) — opens a multi-select picker showing every discovered spec. Each row shows the unit identifier; for Spec Kit features that decompose into multiple worktrees, the row also shows a worktree-count hint (e.g. `003-user-list — 3 worktrees: 2 [P] + 1 phase/`). The picker is a type-to-filter multi-select (identical to the branch picker): type to narrow the rows by case-insensitive substring match against the displayed label, Ctrl-U clears the filter, Space toggles, and Enter confirms. Selecting a filtered row still expands to every underlying entry for that unit, and selections persist across filter changes.

`--from-all-specs` and `--specs` are mutually exclusive — they express opposing intents — and clap rejects any invocation that combines them.

### Picker requires a TTY

The bare `--specs` form requires an interactive terminal. When stdin is not a TTY (CI, scripted invocation, redirected input), git-paw exits with an actionable error pointing at the explicit forms:

```
error: --specs without values requires an interactive terminal
  Use `--specs NAME[,NAME...]` to narrow explicitly, or
  `--from-all-specs` to launch every discovered spec.
```

### Name resolution rules

`--specs NAME` matches against the discovered set using these strategies in order:

1. **Exact match** on the spec id (case-sensitive). Matches OpenSpec change names, Markdown filename stems, or Spec Kit decomposed entry ids like `003-user-list-T009`.
2. **Spec Kit feature-name match** — the value matches a Spec Kit feature directory prefix (e.g. `003-user-list`). All decomposed entries belonging to that feature are launched together.
3. **Spec Kit numeric prefix** — a digits-only value (e.g. `003`) matches a unique feature directory whose name starts with `003` followed by a non-digit boundary. Ambiguous prefixes (two features both starting with `003`) are rejected with the candidate list.

Unknown names error out before any worktrees are created. The error message includes the unresolved name AND the discovered candidate list. There is no partial start.

## Spec Formats

git-paw supports four spec formats: **OpenSpec** (directory-based), **Markdown** (file-based), **Spec Kit** (`specs/<feature>/` with `.specify/` memory, [GitHub Spec Kit](https://github.com/github/spec-kit)), and **Superpowers** (`docs/superpowers/plans/`-based, [obra/superpowers](https://github.com/obra/superpowers)).

### OpenSpec Format (default)

Each pending change lives in its own subdirectory under the specs directory. The subdirectory name becomes the branch identifier.

```
specs/
  add-auth/
    tasks.md          # Required — main prompt
    specs/
      jwt/spec.md     # Optional — supplementary spec
  fix-pagination/
    tasks.md
```

**Telemetry.** The `openspec` CLI, which you and your OpenSpec workers run, sends
anonymous usage telemetry by default. That telemetry comes from the `openspec` CLI, not
from git-paw, which sends none. Setting `OPENSPEC_TELEMETRY=0` turns it off. Set it in
your shell profile (for example `export OPENSPEC_TELEMETRY=0` in `~/.zshrc` or
`~/.bashrc`), not only in your current shell, so that every pane git-paw launches,
worker panes included, inherits it. See the Telemetry notes in
[OpenSpec's README](https://github.com/Fission-AI/OpenSpec#other) for the other
opt-outs it accepts.

**Discovery is by archive status, not task completion.** `--from-all-specs` includes every change subdirectory under `specs/` *except* anything under `specs/archive/`. A change with all tasks marked `- [x]` in its `tasks.md` is still picked up — task-completion is a progress tracker, not a discovery filter. After completing and verifying a change, run:

```bash
openspec archive <change-name>
```

before the next `git paw start --from-all-specs` invocation. `openspec archive` moves the change directory under `specs/archive/<date>-<change>/` and syncs its delta specs into the main specs at `specs/<capability>/spec.md`. The next session won't spawn a worktree for it.

**tasks.md** contains the prompt content sent to the AI CLI. It supports optional YAML frontmatter:

```markdown
---
paw_cli: claude
---

## Implement JWT Authentication

Add JWT token support to the auth module.
```

The `paw_cli` field overrides the CLI for this specific spec; `paw_profile: <name>` instead launches the spec's worker with a worker profile (see [Agent Profiles](agent-profiles.md)). A spec may set one or the other, not both. If neither is set, the default resolution chain applies (see [CLI Resolution](#cli-resolution) below).

Supplementary spec files in `specs/<name>/spec.md` are appended to the prompt with section headers. File ownership can be declared with "Files owned:" or "Owned files:" followed by a markdown list.

#### Workflow commands in worktrees

An OpenSpec boot task prompt tells the agent to run `/opsx:apply <change>`. The
agent's CLI must be able to find that command's definition **from inside its
worktree**. A worktree is populated from a commit, so a definition that lives
in a gitignored or uncommitted CLI directory at the repository root never
reaches a sibling worktree, and the agent improvises a workflow instead.

Either commit the definitions, use `worktree_placement = "child"` (the CLI's
search from a child worktree still finds the root copy), or have git-paw copy
them into every new worktree with `[worktree.env] copy`:

```toml
[worktree.env]
copy = [
  ".claude/commands/opsx/apply.md",
  ".claude/commands/opsx/propose.md",
]
```

`copy` takes **files, not directories**, so list each command file your agents
need (the paths above are one CLI's layout — use wherever yours keeps its
command files). git-paw only copies the files you name; it never writes any
agent CLI's settings or command files itself. `git paw doctor`'s
**spec workflow** row checks this: ✓ when the definitions reach every worktree,
⚠ when they do not or when it cannot tell for your CLI.

### Markdown Format

Flat `.md` files in the specs directory. Each file uses YAML frontmatter to control status and branch mapping.

```
specs/
  add-auth.md
  fix-pagination.md
  design-notes.md      # ignored — no paw_status: pending
```

**Example file (`specs/add-auth.md`):**

```markdown
---
paw_status: pending
paw_branch: add-auth
paw_cli: claude
---

## Implement JWT Authentication

Add JWT token support to the auth module.
```

#### Frontmatter Fields

| Field | Required | Description |
|-------|----------|-------------|
| `paw_status` | Yes | Must be `"pending"` to be included. Other values (`"done"`, `"in-progress"`) are ignored. |
| `paw_branch` | No | Branch name suffix. Falls back to filename stem if absent. |
| `paw_cli` | No | CLI override for this spec. |
| `paw_profile` | No | Worker profile for this spec (instead of `paw_cli`). |

Only files with `paw_status: pending` are picked up.

**Boot prompt.** A Markdown worker's task prompt points it at its `.git-paw/AGENTS.local.md` sidecar, which carries the spec file's body inline, and tells it the spec file is the whole contract. A Markdown spec has no artifact directory, so the prompt names none — in particular, no OpenSpec `openspec/changes/` path.

### Spec Kit Format

Spec Kit projects place each feature in its own directory under `specs/<feature>/`, alongside an optional `.specify/memory/constitution.md` for project-level rules.

```
.specify/
  memory/
    constitution.md            # Optional — project rules / governance
specs/
  001-room-setup/
    spec.md                    # Feature requirements
    plan.md                    # Implementation plan
    tasks.md                   # Required — task list with phases
    checklists/                # Optional — advisory validation criteria
      security.md
  002-poker-voting/
    spec.md
    plan.md
    tasks.md
```

A project still laid out under `.specify/specs/` keeps scanning it when no `dir` is configured and `specs/` does not exist.

**Selecting Spec Kit.** git-paw does not auto-detect the spec system from the filesystem — you set it explicitly. Either configure `[specs] type = "speckit"` with `dir = "specs"` in `.git-paw/config.toml` (`git paw init` prompts you to choose the spec system and writes this section), or pass `--specs-format speckit` for a single launch.

Selecting a spec system for one launch with `--specs-format`:

```bash
# Force Spec Kit even when [specs] config says otherwise
git paw start --from-all-specs --specs-format speckit

# Force OpenSpec on a project that has a `.specify/` folder
git paw start --from-all-specs --specs-format openspec

# Force Superpowers on a project with docs/superpowers/plans/
git paw start --from-all-specs --specs-format superpowers
```

**`tasks.md` decomposition.** Spec Kit's `tasks.md` files use `## Phase N: <Name>` headings and `- [ ] T<NNN>` task lines. git-paw decomposes the **current phase** (the first phase with any incomplete task) into one worktree per kind:

- Each incomplete, *parallel-ready* `[P]`-marked task → its own worktree on `task/<task-id>-<slug>` (one agent per task, parallel).
- All remaining incomplete tasks → one *consolidated* worktree on `phase/<feature>-<phase-slug>`, in `tasks.md` order (one agent works through them sequentially, since the absence of `[P]` indicates shared files or context).

A `[P]` task is parallel-ready only when no open non-`[P]` task comes before it in the phase, and its description names no other open task id of the phase (such as `uses the store from T009`). Any other `[P]` task joins the consolidated worktree at its position, so it never runs ahead of the work it needs.

```
## Phase 2: Foundational
- [ ] T009 [P] Contract test POST /auth/otp/request   → task/t009-contract-test-...
- [ ] T010 [P] Contract test POST /auth/otp/verify    → task/t010-contract-test-...
- [ ] T011 Setup database schema                       ┐
- [ ] T012 Create auth tables                          ├ phase/<feature>-foundational
- [ ] T013 Seed test data                              ┘
```

In this example, one feature directory produces three worktrees and three branches. This "one Spec Kit feature → multiple branches" model is intentional — `[P]` tasks parallelise across worktrees; non-`[P]` tasks sequence within a single worktree.

**Phase advancement.** Phases earlier than the current one are assumed complete (all `- [x]`). Phases later than the current one are deferred — they only produce worktrees on a future scan, after every task in the current phase has been ticked off. Fully completed features (every task in every phase is `- [x]`) are skipped silently.

**One feature per wave.** `--from-all-specs` (and the MCP `from_all_specs` option) launches only the first feature, in directory order, that has an open task. Every other open feature is named on stderr as held, with its current phase:

```
held: 002-voting (phase 1: Setup) waits for the current wave to merge; set [specs] wave = "all-features" to launch it now
```

Because the current phase is read from the main checkout's `tasks.md`, a feature's next phase only launches after the current phase's checkbox writebacks have merged — the "Phase 1 must merge first" rule a Spec Kit plan states. Set `[specs] wave = "all-features"` to launch the current phase of every feature at once. A `--specs` or picker selection is never narrowed.

**Human-only tasks.** Mark a task a person must do with `[HUMAN]` (any case), before or after `[P]`: `- [ ] T005 [HUMAN] Register the OAuth app`. Such a task is never given to a worker. When a current phase's only open tasks are human-only, that feature launches nothing and the launch prints `waiting on a human: <feature> (<task ids>)` and stops without launching anything. In the default one-feature wave this holds the whole wave: git-paw does not skip past a stated gate.

**Parallel siblings.** Each `[P]` worker's prompt lists the other `[P]` tasks of its phase, with their branches, under *Running in parallel*. Those siblings are on unmerged branches, so their exports are not available: a worker that needs a sibling's type or function asks the orchestrator instead of re-declaring it. A lone `[P]` task gets no list.

**Boot prompts.** Each Spec Kit worktree's `.git-paw/AGENTS.local.md` sidecar contains:

1. **Feature Context** — the full `spec.md` content.
2. **Implementation Plan** — the full `plan.md` content (omitted when absent).
3. **Validation Criteria (advisory)** — each `checklists/<file>.md` content under its own heading. Checklists are advisory.
4. **Your Task** — the single task description (`task/...` worktrees) or the ordered task list plus sequential-execution + `- [x]` writeback + `agent.artifact` (with `status: "done"`) instructions (`phase/...` worktrees).

**Task writeback.** Agents working in a `phase/...` worktree flip `- [ ]` to `- [x]` in the worktree's `tasks.md` as they complete each task. The writeback may be committed alongside the task's code change or as a separate commit. Per-line edits across worktrees are merged by git in the normal way. The [conflict detector](conflict-detection.md#ownership-violation) exempts the shared `tasks.md` from forward-conflict, in-flight and ownership-violation detection.

**Constitution wiring.** With `[specs] type = "speckit"` and no explicit `[governance] constitution` setting, git-paw probes `<specs dir>/../memory/constitution.md`, then `<specs dir>/../.specify/memory/constitution.md` (normally `.specify/memory/constitution.md`) and, when it exists, wires it in as the governance constitution automatically — so a project that already has a Spec Kit constitution gets it configured for free. An explicit `[governance] constitution` value always wins; see [Configuration → Spec Kit constitution auto-wiring](../configuration/README.md#spec-kit-constitution-auto-wiring).

### Superpowers Format

[obra/superpowers](https://github.com/obra/superpowers) is a multi-CLI methodology plugin whose `writing-plans` skill saves implementation plans as flat Markdown files under `docs/superpowers/plans/`. git-paw scans those plans — **one worktree per incomplete plan**.

```
docs/superpowers/plans/
  2026-07-20-add-auth.md       # one plan = one worktree
  2026-07-21-export-csv.md
```

Unlike Spec Kit, a superpowers plan is **not** fanned out into per-task worktrees — a plan is a sequential TDD chain meant for a single `subagent-driven-development` worktree, so each plan file maps to exactly one branch: `plan/<plan-file-stem>`.

**Plan structure.** Each plan carries a header (`**Goal:**`, `**Architecture:**`, `**Tech Stack:**`) and one or more `### Task N: <name>` sections, each with a `**Files:**` block (exact paths) and bite-sized `- [ ]` checkbox steps plus `Run:` verification commands.

**Discovery.** A plan is picked up when it has at least one incomplete `- [ ]` step. A plan whose every step is `- [x]` is skipped (with a warning); a `.md` file with no `### Task`/step lines — e.g. a design doc under `docs/superpowers/specs/` — is skipped silently.

**Selecting Superpowers.** As with every format, git-paw does not auto-detect it — configure `[specs] type = "superpowers"` with `dir = "docs/superpowers/plans"` (`git paw init` prompts you to choose the spec system), or pass `--specs-format superpowers` for a single launch.

**Boot prompt.** Each worktree's `.git-paw/AGENTS.local.md` sidecar contains: **Plan Context** (Goal / Architecture / Tech Stack), **Your Tasks** (the plan's task sections with their `Files:` and `Run:` metadata), and an **Execution** instruction to work the steps in order, flip `- [ ]` → `- [x]` in the plan file as each lands, and commit your work when every step shows `- [x]`; the post-commit hook will auto-publish your completion.

## Configuration

Configure spec scanning in `.git-paw/config.toml` (or the global config):

```toml
# Default CLI for spec-mode launches (bypasses picker when set).
default_spec_cli = "my-cli"

# Prefix for spec-derived branch names (default: "spec/").
branch_prefix = "spec/"

# Spec scanning configuration.
[specs]
dir = "specs"         # Directory containing spec files (relative to repo root)
type = "openspec"     # "openspec" (default), "markdown", "speckit", or "superpowers"
```

The interpretation of `dir` depends on the format:

- **`openspec`** — directory of change subdirectories (`<dir>/<change>/tasks.md`).
- **`markdown`** — directory of `.md` files (`<dir>/<spec>.md`).
- **`speckit`** — directory of feature subdirectories (`<dir>/<feature>/tasks.md`); typically `specs`. With no `dir`, a project that has only the legacy `.specify/specs/` keeps scanning it.
- **`superpowers`** — directory of flat plan files (`<dir>/<plan>.md`); typically `docs/superpowers/plans`.

### Branch Naming

Branch names depend on the format:

- **OpenSpec:** `<branch_prefix><id>` where ID is the subdirectory name. `specs/add-auth/` with prefix `spec/` becomes branch `spec/add-auth`.
- **Markdown:** `<branch_prefix><id>` where ID is `paw_branch` (if set) or the filename stem. `specs/add-auth.md` with prefix `spec/` becomes branch `spec/add-auth`.
- **Spec Kit:** branch prefix is `task/` or `phase/` depending on the entry kind; `branch_prefix` is **not** applied. Example: `specs/003-user-list/tasks.md` with task `- [ ] T009 [P] Add login form` produces branch `task/t009-add-login-form`. The part after `task/` or `phase/` is capped at 48 characters, cut at the last `-` within them: `T012 [P] Implement the websocket reconnection handler with exponential backoff` produces `task/t012-implement-the-websocket-reconnection`. When the cap would give two entries of one scan the same branch, the launch is refused before any worktree is created, naming both ids. A worktree created before the cap keeps its long branch; `finish` or `remove` it before relaunching that task, or the new short branch sits beside it.
- **Superpowers:** `plan/<slugified plan-file stem>`; `branch_prefix` is **not** applied. Example: `docs/superpowers/plans/2026-07-20-add-auth.md` produces branch `plan/2026-07-20-add-auth`.

Spec Kit and Superpowers derive their branch name from spec text — a task
description, a plan-file stem — by lowercasing it and replacing every character
outside `[a-z0-9_]` with `-`. **Underscores survive into the branch name.** A
task reading `- [ ] T001 [P] Create ROOM_SETUP.md` produces branch
`task/t001-create-room_setup-md`, and a plan file `add_auth.md` produces branch
`plan/add_auth`: `_` is legal in a git ref, and the branch is durable state that
worktree recovery and `--resume` use to look up work, so it is left intact.

The agent's broker `agent_id` is a *separate* derivation from that branch name,
and it does **not** keep `_` — the broker's id grammar forbids it, so the
underscore maps to `-` there. The branch `task/t001-create-room_setup-md`
publishes as agent `task-t001-create-room-setup-md`. See
[Identifier Forms](coordination.md#identifier-forms--branch-vs-agent_id) for the
full conversion.

## CLI Resolution

When a spec-mode launch runs, CLIs are resolved in priority order:

1. **`--profile` or `--cli` flag** (highest, mutually exclusive) — applies to all specs, no prompt
2. **`paw_profile` or `paw_cli` in spec** — per-spec override from frontmatter
3. **`default_spec_cli` in config** — fills remaining specs without prompt
4. **`default_profile`, else `default_cli`, in config** — pre-selects in picker for remaining
5. **Interactive picker** (lowest) — prompts for any unresolved specs; it lists worker profiles after the CLIs

A `--profile`, `paw_profile` or `default_profile` naming no profile, or a
delegate profile, fails the launch with an error naming the value and where it
came from; so does a spec setting both `paw_profile` and `paw_cli`.

```bash
# Override all specs to use claude
git paw start --from-all-specs --cli claude

# Use per-spec paw_cli and default_spec_cli from config
git paw start --from-all-specs

# Narrow to a subset
git paw start --specs add-auth,fix-session --cli claude

# Preview without executing
git paw start --from-all-specs --dry-run
git paw start --specs add-auth --dry-run
```

## Combining `--from-all-specs` with coordinated mode

`--from-all-specs --coordinated` (or `--from-all-specs` with `default_mode = "coordinated"`
in your config) engages the orchestrator flow against the discovered specs.
git-paw scans the configured specs directory, creates one worktree per spec,
and builds one tmux session with the per-spec agent panes (from pane 1 below
the dashboard at pane 0 when the dashboard is enabled, else from pane 0) — the orchestrator runs outside the session, reading
the context rendered into `.git-paw/AGENTS.local.md` — then returns with an
attach hint (or, with `--unattended`, runs the in-process drive loop instead)
— same coordinated-mode architecture as `--branches`-driven sessions, just with
branches discovered from specs.

The [CLI Resolution](#cli-resolution) chain above applies identically here —
`--coordinated` never bypasses or alters it. In particular, `default_spec_cli`
is honoured for a spec-driven worker pane exactly as it is without
`--coordinated`, so a `[clis.<name>]` sandbox pinned via `default_spec_cli`
cannot be silently swapped for a different CLI just because the launch went
through the orchestrator flow. `git paw doctor` also reports the effective
spec-worker CLI and warns if a configured `default_spec_cli` is never
actually reachable by any discovered spec — see [Doctor](doctor.md).

```bash
# Spec-driven session in coordinated mode
git paw start --from-all-specs --coordinated

# Same outcome via default_mode = "coordinated" in .git-paw/config.toml
git paw start --from-all-specs

# Bare mode for this session even if default_mode = "coordinated"
git paw start --from-all-specs --bare
```

A spec-mode launch refuses to start when a selected spec has uncommitted
changes, in bare and coordinated mode alike. Worktree agents check out
committed history, so they would not see an untracked or modified spec. The
launch exits with code 2 before it creates any worktree, session file or tmux
server, and names each spec:

```text
error: 1 spec(s) have uncommitted changes and worktree agents would not see them: my-change
commit them first, or pass --force to launch anyway
```

Commit the specs and launch again, or launch anyway with
`git paw start --from-all-specs --force`, which prints one warning naming the
specs it ignored. The refusal applies in coordinated mode as well as bare
mode. A `--dry-run` preview never refuses: it prints one warning naming the
specs and shows the plan. Specs kept outside the repository (for example
`[specs] dir = "../shared-specs"`) are not checked. Each spec is
checked where its format keeps it: an `OpenSpec` change under
`openspec/changes/<id>/`, a Spec Kit feature directory, or a Markdown spec
file.

When `[broker] enabled = true` — the broker defaults to disabled and must be
opted into explicitly in config (coordinated mode does not turn it on for
you) — each spec agent pane receives a boot block via `tmux send-keys`
carrying its `BRANCH_ID`, broker URL, and the patterns for publishing through
the bundled `broker.sh` helper. This applies to both spec-mode-only
(`--from-all-specs` in bare mode) and coordinated mode; a spec-mode-only
launch additionally submits the boot block (rather than leaving it
pre-filled) and appends the task prompt naming the agent's spec assignment,
so the agent starts work without a human completing the prompt by hand — see
[Boot-block submission and task-prompt injection](#boot-block-submission-and-task-prompt-injection)
below.

## Boot-block submission and task-prompt injection

Not every launch path treats its agent pane's initial prompt the same way:

- **Bare `git paw start`** (no spec selection) pre-fills the boot block —
  followed by the [worktree rule](coordination.md#the-worktree-rule) naming
  that pane's own worktree root — into the pane's input line and stops. No
  `Enter` is sent. This is deliberate: the launch is human-driven, so you
  type your actual task after the boot instructions and submit it yourself.
- **A spec-driven launch** (`--specs` / `--from-all-specs`, with or without
  `--coordinated`) has no human typing the task — the task comes from the
  spec — so leaving the prompt pre-filled would strand the agent with
  nothing to act on. Both the orchestrator path and the bare
  spec-mode path submit the agent's prompt automatically: the text is
  injected, then — after a brief per-CLI settle delay — a separate `Enter`
  submits it. That prompt is the boot block (when the broker is enabled),
  the task prompt's prose naming the agent's spec assignment, and the
  worktree rule, joined by blank lines.
- With `[broker] enabled = false`, the **bare** spec-mode path
  (bare `--specs` / `--from-all-specs`, no `--coordinated`) injects no boot
  block — it is broker-specific content — but still injects and submits the
  task prompt, since the agent's assignment does not depend on the broker.
  The **coordinated** path builds its agent panes' prompt the same way
  regardless of whether the broker is enabled, so a coordinated-mode agent
  still receives a boot block even with the broker off; only its
  broker-coordination instructions are then inert.

Every launch path also composes its pane's command from the [resolved
approval flags](../configuration/README.md#coordinated-mode) (`[workers] approval` and
any per-CLI `approval_args` override) — a bare or spec-driven launch is not
exempt just because no orchestrator is watching.

## The workflow entry point

A spec format may declare a **workflow entry point**: one command line that
brings the agent into the format's native workflow, so it walks its task list
and ticks tasks off rather than improvising a private process. Today only
OpenSpec declares one — `/opsx:apply <id>`. Markdown, Spec Kit, Superpowers
and the no-spec `--branches` path declare none.

When a format declares an entry point, a launch that submits the agent's
prompt sends **two messages**, not one:

1. the composed prompt above (boot block + task prose + worktree rule), and
2. the entry point on its own, as a separate composer line with its own
   `Enter`.

The command used to sit inside the task prompt's prose, at the end of a
sentence — and a weaker model read that sentence and *narrated* the command
instead of running it, going idle with the work untouched. Submitted alone,
the line is what a paste-aware CLI parses as a slash-command invocation,
which is the behaviour the agent needs. The text comes only from the spec
format's own bundled template; git-paw's code names no workflow command, so a
format whose apply invocation changes changes only its template.

A pane whose format declares no entry point receives exactly one message, and
the launch does not wait on it at all.

### The idle wait

git-paw does not type the second message the instant the first one is sent.
Typing into a CLI that is still working is unpredictable — a slash command
dropped into a busy composer may be queued as text, run later, or discarded,
and a keystroke that lands on a live permission prompt *answers* it. So after
the first message's `Enter`, the launch waits until the pane is **idle**:

- no live permission prompt,
- not mid-response, and
- an input box that is empty, or whose shape the CLI's
  [prompt-shape profile](cli-prompt-profiles.md) does not recognise,

observed on two consecutive captures. A single idle-looking capture is not
enough: the instant between the `Enter` and the CLI starting its turn reads
as idle too. Immediately before typing, git-paw captures the pane once more
and types nothing unless it is still idle — so a pane that raised a prompt or
started responding in the meantime receives no stray keystroke. The entry
point is then submitted with the same split-send the first message used:
literal text, settle delay, separate `Enter`.

Every waiting pane is polled in one loop, concurrently, under a single
~120-second budget — so a session's launch grows by its *slowest* first turn,
not by the sum of them. The OpenSpec prose tells the agent its workflow
command is coming, which keeps that first turn short.

This wait happens **before** the launch attaches you to the session (and
before `git paw add` prints its confirmation), so git-paw announces it first:

```
Waiting for 3 agent(s) to go idle before submitting their workflow command (up to 120s)...
```

If you see that line and nothing after it for a while, a pane is still
working or is sitting at a permission prompt — attach in another terminal
with `tmux attach -t paw-<project>` to see which.

A CLI git-paw has no profile for matches none of the markers above and
therefore reads as idle. At worst its entry point follows the first message
almost immediately — exactly what that CLI's own input queue would see from a
human typing two messages in a row.

### If a pane never goes idle

When the budget elapses with a pane still busy or still sitting at a
permission prompt, git-paw types **nothing** into it and prints a warning to
stderr naming the pane, the agent, and the exact line to submit:

```
warning: pane 2 (spec-add-auth) did not go idle within 120s, so its workflow
command was not submitted; once the agent is idle, submit: /opsx:apply add-auth
```

The launch continues normally — the agent has its assignment and its boot
block, it simply has not been dropped into its spec workflow. Attach to the
session, answer whatever the pane is waiting on, and type the quoted command
into that pane yourself. An unattended run leaves the same line in its output
for an orchestrator to act on.

## `git paw add` and paused sessions

`git paw add` to a **running** session follows the same rule: the new agent's
prompt is submitted, then its entry point once its pane goes idle.

`git paw add` to a **paused** session submits nothing — the pane is created
but the prompt is held in the session record for the restart. The entry point
is held alongside it. `git paw start` then submits the held prompt, waits for
the pane to go idle, submits the entry point, and clears both. A session
receipt written by an earlier git-paw carries no held entry point and
restarts exactly as it did before; see [Pause and Resume](pause.md).

## Non-interactive launches

If `git paw start` is invoked from a non-interactive terminal — CI, scripted
invocation, or a harness tool that pipes stdin — git-paw skips the auto-attach
step and prints an attach hint instead:

```
Session 'paw-myproject' started in detached mode.
Attach with:  tmux attach -t paw-myproject
```

Coordinated mode never auto-attaches, interactive terminal or not: the
orchestrator is your own agent session outside tmux, and (without
`--unattended`) the launch prints `Coordinated session '<name>' launched with
<N> coding agent(s).`, the orchestrator-context path
(`.git-paw/AGENTS.local.md`), and the same `Attach with:` hint. Attach later from a real
terminal:

```bash
tmux attach -t paw-myproject
```
