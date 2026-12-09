# Configuration

git-paw uses TOML configuration files at two levels, with repo-level settings overriding global ones.

## Config File Locations

| Level | Path | Purpose |
|-------|------|---------|
| Global | `~/.config/git-paw/config.toml` (Linux; `$XDG_CONFIG_HOME/git-paw/config.toml` when that is set) or `~/Library/Application Support/git-paw/config.toml` (macOS) | Default CLI, custom CLIs, global presets |
| Per-repo | `.git-paw/config.toml` (in repo root) | Repo-specific overrides |

Both files are optional. git-paw works with sensible defaults when no config exists.

To validate both files, run `git paw config check`. It checks each file on its own,
lists every unknown, deprecated or invalid key with its file and a remedy, and
never changes a file; add `--strict` in CI to fail on warnings too. See
[`git paw config check`](../cli-reference.md#git-paw-config-check).

### User skill overrides

Beside the global config file, git-paw reads personal skill overrides from
`<config_dir>/git-paw/agent-skills/<name>/SKILL.md` — `~/.config/git-paw/agent-skills/`
on Linux (`$XDG_CONFIG_HOME/git-paw/agent-skills/` when that is set) or
`~/Library/Application Support/git-paw/agent-skills/` on macOS. A repository's
`.agents/skills/` wins over them, and they win over the embedded defaults. See
[Skill Templates → Skill Resolution](../user-guide/skill-templates.md#skill-resolution).

## Full Config Example

```toml
# Schema version of this file's layout (absent means 1; see
# "Compatibility and versioning")
version = 2

# Start mode when neither --coordinated nor --bare is given: "coordinated"
# or "bare". Omit it to be asked at each `git paw start`.
# default_mode = "coordinated"

# CLI pre-selected in the interactive picker when --cli is not provided
default_cli = "my-cli"

# Default CLI for spec-mode launches (--from-all-specs, --specs); bypasses picker when set
# default_spec_cli = "my-cli"

# Prefix for spec-derived branch names (default: "spec/")
# branch_prefix = "spec/"

# Documentation site the bundled docs-fetch helper consults on demand
# (default: git-paw's published docs). Set to retarget a fork or mirror.
# docs_base_url = "https://bearicorn.github.io/git-paw"

# Enable mouse mode in tmux sessions (default: true)
mouse = true

# Where agent worktrees are created: "child" (in-repo .git-paw/worktrees/)
# or "sibling" (../<project>-<branch>). Absent = "sibling"; git paw init
# writes "child" for new repos and backfills it into a config that omits it.
worktree_placement = "child"

# Pane affordances: double-line borders, per-pane labels, active-pane highlight
# (default: true; set false to inherit your own tmux styling)
# [layout]
# border_affordances = true
# max_agents = 25        # most coding agents per session (--max-agents overrides)
# agents_per_row = 5     # most agent panes per grid row

# How `git paw finish` integrates a branch the target cannot fast-forward to
# (default: "ff-only"; --ff-only / --merge-commit override it per invocation)
# [finish]
# strategy = "ff-only"   # or "merge-commit"

# Per-worktree runtime isolation (all opt-in; absent = no copying, no
# .env.local, no hook). Files are copied verbatim into each worktree; each
# worktree gets its own port block base + slot * stride (keep stride >= vars
# length); hooks run your own commands at worktree create/remove.
# [worktree.env]
# copy = [".env", ".env.development"]
# [worktree.ports]
# base   = 3000
# stride = 10
# vars   = ["PORT", "VITE_PORT"]
# [worktree.hooks]
# on_create = "scripts/paw-db-branch.sh {worktree_id}"
# on_remove = "scripts/paw-db-drop.sh {worktree_id}"
# [worktree.shared_deps]
# links = [".yarn/cache"]   # a gitignored, repo-local download cache

# Custom CLI definitions
[clis.my-agent]
command = "/usr/local/bin/my-agent"
display_name = "My Agent"

[clis.local-llm]
command = "ollama-code"
display_name = "Local LLM"

# A wrapper committed to the repository: a relative path containing `/` is
# resolved against the main working tree, from any subdirectory or worktree.
[clis.wrapped]
command = "scripts/agent-wrap"

# A Claude Code variant pinned to one model: `family` gives it Claude's native
# flags, session templates and MCP form; `args` is appended to every launch.
[clis.sonnet]
command = "claude"
family = "claude"
args = "--model sonnet"

# A custom CLI is also the seam for the optional FS-scoped sandbox: point
# `command` at a wrapper that execs the real CLI under sandbox-exec/bwrap.
# git-paw launches the configured `command`, so it may be the wrapper's path;
# the wrapper need not be on PATH. See the FS-Scoped Sandbox guide.
# Declare it with `sandbox = "wrapper"` so `git paw doctor` reports it:
# [clis.claude-sandboxed]
# command = "/home/me/bin/claude-sandboxed"
# family = "claude"
# sandbox = "wrapper"
#
# Or use a CLI's own sandbox: `sandbox = "native"` passes the provider's
# native sandbox arguments (Codex: --sandbox workspace-write), or
# `sandbox_args` when set.
# [clis.codex]
# command = "codex"
# sandbox = "native"

# Named presets for quick launch
[presets.backend]
branches = ["feature/api", "fix/db"]
cli = "claude"

[presets.frontend]
branches = ["feature/ui", "feature/styles"]
cli = "codex"

# Spec scanning configuration
# [specs]
# dir = "specs"
# type = "openspec"    # "openspec", "markdown", "speckit", or "superpowers"
# wave = "feature"     # Spec Kit: "feature" (default) or "all-features"

# opsx (OpenSpec) role gating — active only under the OpenSpec engine
# [opsx]
# role_gating = "warn"  # "warn" (default), "block", or "off"

# Session logging configuration. Each run is recorded under
# .git-paw/logs/<session>-<started>/ (owner-only; may contain secrets).
# [logging]
# enabled = false
# Set false to keep the manifest and broker events but skip terminal output.
# capture_terminal = true
# Keep only the newest N session records; unset keeps them all.
# retain_sessions = 10

# Agent coordination broker
# [broker]
# enabled = false
# port = 9200        # unset: a per-repository port in 9120-9919
# bind = "127.0.0.1"
# wave_stall_minutes = 30

# Dashboard pane: a usage-and-events view at pane 0. Needs the broker;
# `git paw start --dashboard` turns it on for one launch.
# [dashboard]
# enabled = true

# Pointers to user-maintained governance docs (all optional)
# [governance]
# adr = "docs/adr"
# test_strategy = "docs/test-strategy.md"
# security = "docs/security-checklist.md"
# dod = "docs/definition-of-done.md"
# constitution = ".specify/memory/constitution.md"
# readme = "README.md"
# docs = "docs/src"

# Coordinated mode (see "Coordinated mode" below)
# [orchestrator]
# cli = "claude"
# [orchestrator.gates]
# test_command = "just check"
# [orchestrator.escalation]
# enabled = true
# [workers]
# approval = "auto"
# [workers.tell]
# mode = "feedback"
# [drive]
# manual_approvals_log = true
# [drive.correction]
# auto_loopback = true
# [drive.conflict]
# window_seconds = 120
# [drive.learnings]
# enabled = false
```

## Upgrading an Existing Config

`git paw init` is the upgrade path after a version bump: re-run it in an
already-initialised repo and it brings `.git-paw/config.toml` up to the current
defaults. The migration is **strictly additive** — it appends

- a [`default_mode`](#default_mode) line when the file has neither
  `default_mode` nor a version-1 `[supervisor]` table (init asks "Use
  coordinated mode by default?" in an interactive terminal — on yes it also
  asks for a test command and appends `[orchestrator.gates] test_command` —
  and writes `default_mode = "bare"` otherwise), and
- any **top-level default key** the file is missing, written with its
  generated-default value (for example `worktree_placement`, added in v0.8.0,
  and the schema [`version`](#version)). A key you already declared is never
  changed. `version = 2` is added only to a file with no `[supervisor]`
  table: a version-1 file is left unversioned and byte-identical, and init
  prints one line pointing at `git paw config migrate`, which rewrites the
  file with the version-2 names (see [Migrating from `[supervisor]`](#migrating-from-supervisor)).
  When the stamped file is a version-1 file that implied the dashboard, init
  writes `[dashboard] enabled = true` with it (see
  [Version-1 configs keep their dashboard](#version-1-configs-keep-their-dashboard)).

An existing but empty `config.toml` is instead seeded with the full generated
template. The other sections appear in the template only as commented examples,
so they are not appended to a file you have already written.

It never modifies or removes a section, a key, or a commented example you have
already set, so your customised settings survive verbatim. Once the start
mode (`default_mode`, or a version-1 `[supervisor]` table) and every top-level
default key are present the config is left untouched, and
— if nothing else needed creating — init reports
`Already initialized. Nothing to do.` (The bundled skill packages under `.git-paw/skills/`,
their `.git-paw/scripts/` compatibility copies and the `AGENTS.md` pointer section are
refreshed on every run; each is reported as `Updated` only when its content
changed, and any such change closes with `Initialized git-paw.` instead.)

When something is added, init names it:

```text
  Updated .git-paw/config.toml (added missing keys: worktree_placement)
```

One backfilled key can change behaviour — see
[`worktree_placement`](#worktree_placement) for the warning init prints in that
case.

## Settings Reference

### `version`

The schema version of the file's layout: a positive integer, written as the
first top-level key. The current version is **2**. A file without it is read
as version 1, the layout every git-paw release before this key accepted, so
existing configs need no change: a version-1 file is migrated in memory as it
loads (see [Migrating from `[supervisor]`](#migrating-from-supervisor)).
git-paw writes `version = 2` whenever it saves a config (`git paw add-cli`,
`git paw remove-cli`), the `git paw init` template declares it, and `init`
adds it to an existing config that lacks it and has no `[supervisor]` table.

```toml
version = 2
```

A file declaring `version = 2` that still contains a `[supervisor]` table
fails to load with an error naming the file and the table.

A file declaring a version newer than the running git-paw supports fails to
load with an error naming the file and both versions — upgrade git-paw. A
version of `0`, a negative number, or a non-integer fails to load too.

### `default_mode`

The start mode `git paw start` uses when neither `--coordinated` nor `--bare`
is passed: `"coordinated"` (the broker and agent boot prompts, plus the
dashboard when [`[dashboard] enabled`](#dashboard) is set, with your own agent session as the orchestrator — see
[Coordinated mode](#coordinated-mode)) or `"bare"` (worktrees and agent panes
only). Any other value fails the load with an error naming the key and both
accepted values. Absent, `git paw start` asks "Start in coordinated mode?"
(and starts bare without asking when stdin is not a terminal or on
`--dry-run`); `default_mode = "bare"` is an explicit opt-out that never asks.

```toml
default_mode = "coordinated"
```

The start mode resolves in this order, first match wins:

1. `--bare` → bare (no prompt, regardless of config).
2. `--coordinated` or `--unattended` → coordinated (no prompt).
3. `default_mode = "coordinated"` → coordinated (no prompt).
4. `default_mode = "bare"` → bare (no prompt).
5. No `default_mode` and `--dry-run` → bare (no prompt).
6. No `default_mode` → prompts "Start in coordinated mode?"; when stdin is
   not a terminal, bare without prompting.

`default_mode` is read after migration, so a version-1 `[supervisor] enabled =
true` resolves as `"coordinated"`, and `enabled = false` or a `[supervisor]`
table without `enabled` as `"bare"`. `--coordinated` and `--bare` are mutually
exclusive, and so are `--unattended` and `--bare`. The deprecated spellings
`--supervisor` and `--no-supervisor` still parse as `--coordinated` and `--bare`
until 1.0.0, with a warning.

### `default_cli`

The AI CLI pre-selected in the interactive CLI picker when `--cli` is not
passed — you can still choose any other listed CLI. It does **not** skip the
picker: the assignment-mode prompt and the CLI picker still appear, and in
per-branch mode every branch's picker starts on this CLI too. Unset, or naming
a CLI that is not available, the picker starts on its first entry. `--cli`
skips the CLI prompt entirely.

```toml
default_cli = "my-cli"
```

### `default_profile`

A worker profile (`[profiles.<name>]` with `kind = "worker"`, see
[Agent profiles](#agent-profiles)) pre-selected in every interactive CLI
picker, ahead of `default_cli`. Like `default_cli` it never skips a picker;
a launch with no picker (`git paw add`, `git paw start --coordinated
--branches`) falls back to it before `default_cli`. A value naming no
profile, or a delegate profile, fails any launch that consults it.

```toml
default_profile = "routine"
```

### `default_spec_cli`

The AI CLI to use by default when launching with `--from-all-specs` or `--specs`. When set, skips the CLI picker for any specs that don't have a `paw_cli` override.

```toml
default_spec_cli = "my-cli"
```

See [Spec-Driven Launch](../user-guide/spec-driven-launch.md) for the full CLI resolution chain.

### `branch_prefix`

Prefix prepended to spec-derived branch names. Defaults to `"spec/"`.

```toml
branch_prefix = "spec/"
```

For example, a spec with ID `add-auth` produces branch `spec/add-auth`.

### `mouse`

Enable or disable tmux mouse mode for git-paw sessions. When enabled, you can click panes to switch, drag borders to resize, and scroll with the mouse wheel. This is set per-session and does not affect your other tmux sessions.

```toml
mouse = true  # default
```

### `worktree_placement`

Controls where git-paw creates an agent's worktree, relative to the
repository:

- `"child"` — inside the repo at `.git-paw/worktrees/<branch-slug>`. This is
  the **contained** layout: worktrees live under the project root, so a single
  permission grant for `.git-paw/worktrees/` covers every agent (no scattered
  sibling directories outside the repo). `git paw init` writes this for new
  repos.
- `"sibling"` — beside the repo at `../<project>-<branch-slug>` (the v0.7.0
  layout). This is the **default when the field is absent**, so pre-existing
  repos and sessions created before this field behave exactly as in v0.7.0.

```toml
worktree_placement = "child"
```

The `<branch-slug>` for the child layout is derived from the branch name
alone: `/` becomes `-` and characters outside `[A-Za-z0-9._-]` are stripped
(the project name is not prepended, since the directory already lives under
that project's `.git-paw/worktrees/`). For example branch `feat/auth-flow`
maps to `.git-paw/worktrees/feat-auth-flow/`, and `fix/issue#42` maps to
`.git-paw/worktrees/fix-issue42/`.

> **Gitignore note.** Child worktrees must be ignored or git would try to
> stage them as part of the repo. `git paw init` adds `.git-paw/worktrees/`
> to `.gitignore` automatically. If you opt into `worktree_placement =
> "child"` by editing the config manually (without re-running `git paw
> init`), add `.git-paw/worktrees/` to your `.gitignore` yourself.

Placement only governs **new** worktree creation. Existing worktrees stay
where they are: each session records the concrete worktree path it created,
and resume/status/purge operate on that recorded path — so flipping the
config mid-project never orphans an already-created worktree.

**Backfilled by `git paw init`.** Because `worktree_placement` is a top-level
default key, [re-running `git paw init`](#upgrading-an-existing-config) on a
config that omits it writes `worktree_placement = "child"` — the generated
default, not the `"sibling"` the field resolves to when absent. That is
deliberate: the backfill exists to bring a config up to the current defaults.

If the repo already has worktrees under the previous sibling layout, that
changes where the *next* worktree is created, so init prints a warning:

```text
warning: init backfilled worktree_placement = "child" — new agent worktrees will be created inside the repo at .git-paw/worktrees/.
  1 existing worktree(s) remain in their previous (sibling) location; init did not move them:
    /work/my-project-feat-auth
  To keep the previous layout, set worktree_placement = "sibling" in .git-paw/config.toml;
  otherwise leave it as "child" and new agents will use the contained layout.
```

Init **never moves, deletes, or re-registers a worktree** — it only warns. You
choose:

- **Keep the old layout** — set `worktree_placement = "sibling"` in
  `.git-paw/config.toml`. Init leaves an explicitly-set value alone on every
  later run.
- **Adopt the contained layout** — leave the backfilled `"child"`. Existing
  worktrees stay beside the repo and keep working (their recorded paths are
  unchanged); only newly created ones land in `.git-paw/worktrees/`.

A config that already sets `worktree_placement` (to either value) is never
touched, and the key is never duplicated.

### `docs_base_url`

Base URL of the documentation site the bundled [docs-fetch
skill](../user-guide/docs-fetch.md) consults on demand. Defaults to git-paw's
published documentation site; set it so a fork or mirror can point the helper
at its own docs.

```toml
docs_base_url = "https://bearicorn.github.io/git-paw"
```

The `docs-fetch.sh` helper resolves this value from `.git-paw/config.toml` for
both discovery (`llms.txt`) and page retrieval, falling back to the built-in
default when the field is absent. Documentation lookup is best-effort: an
unreachable site or missing page never blocks the agent.

## Worktree runtime provisioning

git-paw isolates each agent's *source* — every agent gets its own worktree —
but not its *runtime*. Sibling worktrees otherwise read the same `.env` and
collide on the same ports the moment two agents start a dev server, preview, or
debugger. The `[worktree]` table gives each worktree its own copy of the env
files you name, its own block of ports, and a pair of hooks for whatever else
your stack needs isolated.

Every sub-table is **opt-in**. With none present, worktree creation behaves
exactly as it did before this table existed: no files are copied, no
`.env.local` is generated, and no command runs. git-paw ships the mechanism
only — it assumes no filename, no port, and no stack, so you declare what your
project actually needs.

```toml
[worktree.env]
copy = [".env", ".env.development"]

[worktree.ports]
base   = 3000
stride = 10
vars   = ["PORT", "VITE_PORT"]

[worktree.hooks]
on_create = "scripts/paw-db-branch.sh {worktree_id}"
on_remove = "scripts/paw-db-drop.sh {worktree_id}"
```

### `[worktree.env]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `copy` | list of strings | `[]` | Repository-root-relative files copied into each new worktree |

Each entry is copied **verbatim** from the repository root into the new
worktree, after the worktree is created and before the agent's CLI starts — so
the agent's first read already sees a provisioned checkout.

Entries are files, not directories. Besides env files, `copy` is how an
uncommitted spec-workflow command definition (for example the file behind
`/opsx:apply`) reaches each worktree — one entry per file; see
[Spec-Driven Launch](../user-guide/spec-driven-launch.md#workflow-commands-in-worktrees).

The propagated file is an **independent copy, never a symlink**. That is
deliberate: a symlinked `.env` is shared mutable state across every agent, which
is the exact silent runtime corruption worktrees exist to prevent. A copy
diverges cleanly instead, and any drift surfaces at merge time.

A declared file that does not exist at the repository root is **skipped with a
warning** and the worktree is still created — per-branch divergence is normal
and a missing optional env file should not cost you a session. Entries that are
absolute paths, or that escape the repository root with `..`, are rejected with
a warning; provisioning only ever reads from the repository and writes into the
worktree.

### `[worktree.ports]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `base` | integer (u16) | `0` | First port of the first worktree's block |
| `stride` | integer (u16) | `0` | Block size per worktree |
| `vars` | list of strings | `[]` | Env-var names that receive sequential ports within the block |

Each worktree holds a **runtime slot** and its block starts at
`base + slot * stride`. The Nth entry of `vars` receives
`base + slot * stride + N`. With the example above, the first worktree gets
`PORT=3000` / `VITE_PORT=3001` and the second gets `PORT=3010` /
`VITE_PORT=3011`.

The assignments are written into a delimited managed block in the worktree's
`.env.local` — the override layer most stacks load last:

```
# >>> git-paw (managed) >>>
PORT=3000
VITE_PORT=3001
# <<< git-paw (managed) <<<
```

Anything you keep in `.env.local` outside that block is preserved, and
regenerating the block is idempotent. A copied `.env` is **never** modified;
offset ports live only in `.env.local`.

An empty `vars` list writes no port lines at all — git-paw supplies no default
port variables.

> **`stride` must be at least `vars.len()`.** A smaller stride would make
> adjacent worktrees' blocks overlap and hand two live agents the same port.
> git-paw clamps the stride up to the number of vars and warns when it loads a
> config that gets this wrong, but set it correctly — leave headroom for vars
> you add later.

> **Ports are deterministic, not probed.** git-paw does not scan the host for
> free ports, so an assigned port can still be occupied by an unrelated process.
> The trade is simplicity and stability: the same worktree keeps the same ports
> across restarts. If a block clashes with something else on your machine,
> change `base` or `stride`.

### Slots across add/remove churn

The slot is recorded in session state (`runtime_slot` on the worktree entry)
rather than derived from the worktree's position in the list. Position would
shift when a *middle* worktree is removed, handing a newly added agent a live
agent's ports.

A new agent takes the **lowest slot no live agent holds**, so blocks stay
bounded instead of climbing forever, and removing an agent frees its block for
the next `git paw add`. Two concurrently active worktrees are never assigned
overlapping blocks. Session state written before this field existed loads with
no slot and is assigned one on next provisioning.

### `[worktree.hooks]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `on_create` | string | unset | Command run in a new worktree after env/port provisioning, before the agent's CLI starts |
| `on_remove` | string | unset | Command run in the worktree at `git paw remove` / `git paw purge`, before the directory is deleted |

The third shared runtime resource — a **database** — cannot be isolated by a
built-in mechanism, because branching one is entirely stack-specific: a Neon or
PlanetScale branch API, a local `CREATE DATABASE`, a Docker volume, a Redis
namespace. git-paw therefore ships no driver and instead runs *your* command at
the two lifecycle points, letting you provision and tear down whatever
per-worktree resource your stack needs.

```toml
[worktree.hooks]
on_create = "scripts/paw-db-branch.sh {worktree_id}"
on_remove = "scripts/paw-db-drop.sh {worktree_id}"
```

Both keys are optional and independent — declare one, both, or neither. With no
`[worktree.hooks]` table, no command runs and worktree lifecycle is byte-identical
to configuring `[worktree.env]` / `[worktree.ports]` alone.

#### Placeholders

Before the command is executed, git-paw substitutes:

| Placeholder | Expands to |
|---|---|
| `{worktree_id}` | The worktree's stable identifier — the branch-derived slug that also names its directory (`feat/auth-flow` → `feat-auth-flow`) |
| `{worktree_path}` | The worktree's absolute path |

The id is restricted to `[A-Za-z0-9._-]`, so it is always safe to interpolate.
`{worktree_path}` is substituted verbatim — **quote it in your command**
(`db.sh '{worktree_path}'`) if your repository path may contain spaces.

Each command runs through `/bin/sh -c` **with the worktree as its working
directory**, so relative paths in your script resolve against the checkout and
`scripts/paw-db-branch.sh` means the copy in that worktree. Nothing extra is
injected into its environment.

#### `on_create` stdout becomes environment

git-paw reads `on_create`'s standard output and merges every `KEY=value` line
into **the same `.env.local` managed block** the port assignments are written
to. That is how a hook hands its connection details to the agent:

```console
$ cat scripts/paw-db-branch.sh
#!/bin/sh
createdb "paw_$1" >/dev/null
echo "DATABASE_URL=postgres://localhost/paw_$1"

$ cat .git-paw/worktrees/feat-two/.env.local
# >>> git-paw (managed) >>>
PORT=3010
VITE_PORT=3011
DATABASE_URL=postgres://localhost/paw_feat-two
# <<< git-paw (managed) <<<
```

A line counts as an assignment only if it is an identifier
(`[A-Za-z_][A-Za-z0-9_]*`) followed by `=`. Everything else — progress text,
blank lines, your script's chatter — is **ignored**, so a hook is free to be
talkative. The value is taken verbatim to end of line, so a URL keeps its own
`=` signs. Content outside the managed block is untouched, and re-provisioning
the same worktree is idempotent.

Because the ports are written *before* the hook runs, a hook that needs its
agent's port can read `.env.local` and use it.

#### Failure policy

The two hooks fail in deliberately opposite directions:

- **`on_create` non-zero fails that worktree's provisioning**, reporting the
  hook's exit status and its stderr. Handing an agent a half-built runtime is
  worse than refusing to start it.
- **`on_remove` non-zero only warns** and the removal continues. A failed
  teardown must never strand a worktree on disk — so write your teardown script
  to be **idempotent** and reconcilable out of band. git-paw does not track
  external resource state, and a crash or a force-purge can skip the hook
  entirely.

#### Secrets and trust

> **Print secrets to stdout, diagnostics to stderr.** git-paw logs only the
> *names* of the variables a hook merged, never their values, so a
> `DATABASE_URL` carrying a password never reaches a log line or an error. A
> failing hook's **stderr is surfaced**, so anything secret there would be
> printed.

> **`.env.local` is a plain file — gitignore it.** git-paw writes the hook's
> values into the worktree's `.env.local` with ordinary permissions. If your
> repository does not already ignore it, add it, or an agent may commit a
> credential.

> **Hooks run arbitrary consumer commands.** This is by design and is the same
> trust model as `[clis.*].command` and the `[orchestrator.gates]` command keys: the
> command comes from your repository's config file and runs with your
> privileges. git-paw never builds a hook out of broker, network, or
> agent-supplied input. Treat write access to `.git-paw/config.toml` as
> equivalent to command execution on your machine, and review changes to it in
> the same way you review a build script.

### `[worktree.shared_deps]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `links` | list of strings | `[]` | Repository-relative cache directories each worktree reaches through a symlink to the main checkout |

```toml
[worktree.shared_deps]
links = [".yarn/cache"]        # or: [".pip-wheels"], [".cache/downloads"]
```

For each entry, a new worktree gets a symlink at that path pointing at the same
directory in the main checkout, created after the env copies and ports and
before `on_create`. A missing main-checkout directory is created empty first.
`git paw remove`, `git paw purge` and `git paw finish` remove the links before
the `on_remove` hook and before deleting the worktree, so the cache survives.

An entry is **skipped with a warning** — the worktree is still created — when it
is absolute or escapes the repository, is not gitignored in the main checkout,
is ignored only by a directory pattern (`entry/`, which does not match the
link — drop the trailing slash), is reached through a symlink in the main
checkout, has tracked files under it, equals, lies inside or contains build or install
output (`target`, `node_modules`, `.venv`, `venv`, checked whatever your stack),
or already exists in the worktree. Nothing is ever deleted or replaced to make
a link.

Only the listed entries are shared and none is enabled by default. An absent
table, or an empty `links`, creates no link. Most toolchains keep their download
cache outside the repository, where every worktree already shares it; see
[Runtime Isolation](../user-guide/runtime-isolation.md#sharing-a-repo-local-download-cache).

## Custom CLIs

Register custom AI CLIs that aren't in git-paw's built-in detection list.

`command` is an absolute path, a bare name looked up on `PATH`, or a relative
path containing `/` (such as `scripts/agent-wrap`). A relative path is resolved
against the repository's **main working tree**, whatever directory or agent
worktree git-paw runs from, and the pane launches that absolute path — so a
committed wrapper works on every machine without a home-directory path. In the
global config it is relative to whichever repository runs it.

An entry whose `command` does not resolve on this machine is left out of the
picker with one warning. `git paw doctor` reports it, and every other CLI the
config names (`default_cli`, `default_spec_cli`, `[orchestrator].cli`, presets,
worker profiles), as a row in its CLIs group instead. A `default_cli` or
`default_profile` that does not resolve only loses its picker pre-selection;
`default_spec_cli`, a preset's or a worker profile's CLI that does not resolve
refuses the launch before any worktree is created, naming the CLI, the key and
the remedies (`--cli`, install it, or `[clis.<name>] command`).

A `[clis.<name>]` entry has two distinct names, and they are used for
different things:

- **`command` is what the pane launches.** Every launch path — the bare
  start, the spec-driven start, the supervised start, `git paw add`, and
  session recovery — spawns the entry's `command`, not the key. It is
  emitted as exactly one shell word: single-quoted (with embedded single
  quotes escaped) whenever it contains any character outside the portable
  safe set `A-Z a-z 0-9 _ - . / + , : @ %`, so a path containing spaces or
  shell metacharacters is neither word-split nor expanded. Every launch path
  builds the pane command the same way: `command`, then `args`, then the
  approval flags, then the session-id arguments (or, on recovery, the resume
  arguments).
- **The `<name>` key is the CLI's identity.** Approval-flag, session-id and
  resume-template, prompt-profile, settle-delay, and MCP-capability overrides
  all resolve against the key, as does the `cli` recorded in each saved
  worktree entry. A CLI name with no matching entry (a built-in detected
  CLI, or an explicit pass-through name) launches under that name unchanged.
- **`family` decides the built-in rows.** Where the entry sets no override,
  the built-in approval flags, session-id / resume / headless templates and
  MCP default come from the entry's [provider family](../supported-clis.md#provider-families).
  A known CLI name keeps its own family; any other entry is `generic` (no
  built-in rows) unless it declares `family`. The family is never guessed
  from `command`.

So `[clis.claude-variant] command = "claude"` launches `claude` while every
per-CLI override and the saved session still read `claude-variant`; add
`family = "claude"` to give it Claude's native flags and templates too.

> **Ambiguous PATH shims are refused.** When an entry's key is not a known
> CLI name but an executable with that name is also on `PATH` and is a
> different file from the one `command` resolves to, git-paw refuses to
> launch that CLI and names both paths. Before v0.17.0 such a shim (for
> example a sandbox wrapper named after the key) was what ran; now
> `command` runs, so git-paw stops rather than silently bypass the shim.
> Point `command` at the one you mean, or remove the shim. A known name
> (`[clis.claude] command = "/opt/alt/claude"`) is an explicit override and
> is never refused.

### Via config file

```toml
[clis.my-agent]
command = "/usr/local/bin/my-agent"   # absolute path
display_name = "My Agent"              # optional, shown in prompts

[clis.local-llm]
command = "ollama-code"               # binary name (resolved via PATH)
display_name = "Local LLM"

# A claude-family variant that reads a non-default config directory.
[clis.claude-variant]
command = "claude"
# The provider family this entry is a variant of: "claude", "codex", "agy",
# "qwen", "cursor-agent" or "generic". It supplies the built-in approval
# flags, session / headless templates and MCP default wherever this entry
# sets no override. Unset, a known CLI name keeps its own family and any
# other name is "generic". An unknown value fails the config load.
family = "claude"
# Arguments appended verbatim to every launch of this CLI, after `command`
# and before the approval flags. Give each worker profile its own entry.
args = "--model opus"
# Boot-prompt settle delay (ms) before the submit Enter. git-paw injects
# the boot block, waits this long for a paste-aware CLI to settle the
# paste, then sends Enter separately. Default suits most CLIs; raise it
# for a CLI whose large-paste handling needs longer before submit lands.
submit_delay_ms = 1500
# Path to this CLI's claude-format settings file. git-paw never reads, writes,
# or seeds this file; its parent directory is where a claude-family CLI keeps
# its usage reports, so usage attribution looks there first. A leading `~` is
# expanded to the home directory.
settings_path = "~/.config/claude-variant/settings.json"
# Per-approval-level flag overrides, consulted BEFORE git-paw's built-in
# flag table when composing launch commands. Keys are the approval level
# names ("manual" | "accept-edits" | "auto" | "full-auto"); values are appended verbatim to
# the launch command at that level. This is how a variant CLI with no
# built-in table row gets native permission flags (e.g. full-auto for a
# claude-oss variant). Unknown level keys fail the config load.
approval_args = { "full-auto" = "--dangerously-skip-permissions" }
# Templates for assigning and resuming a worker CLI's own session identity.
# Each MUST contain the {{SESSION_ID}} placeholder; a template lacking it is
# rejected at config load, naming the key. Resolution is override → built-in
# → none, same order as approval_args. The built-in table covers `claude`
# (`--session-id {{SESSION_ID}}` / `--resume {{SESSION_ID}}`); a CLI without
# a built-in row and without these overrides launches unchanged (no id
# assigned, no resume on recovery).
session_id_args = "--session-id {{SESSION_ID}}"
resume_args = "--resume {{SESSION_ID}}"
# Arguments that make this CLI run one non-interactive turn reading its
# prompt from stdin — used when the unattended drive loop hands a judgment
# call to a headless orchestrator. Resolution is override → built-in
# (`claude` → `-p`, `codex` → `exec`) → none. An empty string fails the load.
headless_args = "-p"
# Whether this CLI speaks MCP, deciding which form of the coordination boot
# block it receives. Unset by default (and omitted from written config), in
# which case the provider family decides. Only set `true` once
# git-paw's MCP server is registered for THIS CLI — see the field table.
# mcp = true
# Let this CLI's own config folder decide which settings, plugins and skills
# its workers load, instead of the family's operator-config isolation. Auto
# memory and prompt suggestions stay off either way. Default false (omitted
# when written back); see "Customising Workers" in the user guide.
# inherit_operator_config = true

# Per-field overrides of the CLI's terminal-shape markers (readiness
# banner, approval-prompt wording, …), consulted before the embedded
# Claude Code default. See "CLI Prompt-Shape Profiles" in the user guide.
[clis.claude-variant.prompt_profile]
approval_markers = ["proceed? (y/n)"]
```

| Field | Required | Purpose |
|-------|----------|---------|
| `command` | yes | Command or path to the CLI binary — what the pane launches, emitted as one shell word. Must be non-empty; a blank value is rejected at config load, naming the entry. |
| `display_name` | no | Human-readable name shown in prompts. |
| `family` | no | The [provider family](../supported-clis.md#provider-families) this CLI is a variant of: `claude`, `codex`, `agy`, `qwen`, `cursor-agent` or `generic`. Supplies the built-in approval flags, session-id / resume / headless templates and MCP default wherever the entry sets no override, and selects the [per-CLI skill fragments](../user-guide/skill-templates.md#per-cli-fragments) the agent's skill and boot block render. Unset, a known CLI name keeps its own family and any other name resolves `generic`; never inferred from `command`. An unknown value is rejected at config load, listing the accepted values. Omitted when the config is written back. |
| `args` | no | Arguments appended verbatim after `command` on every launch of this CLI (start, `add`, recovery, readiness relaunch), before the approval flags. In a pane, `args` is interpreted by the pane's shell, so it carries the same trust as `command`: quoting and expansion apply, and anyone who can edit the config can run anything there. The headless orchestrator hand-off splits `args` on whitespace instead (no shell, so quoting is not supported there). Put permission flags in `approval_args`, not here. Omitted when the config is written back. |
| `submit_delay_ms` | no | Boot-prompt settle delay (ms) before the submit `Enter`; per-CLI so the launcher stays CLI-agnostic. |
| `settings_path` | no | Path to the CLI's claude-format settings file. git-paw never reads or writes the file itself — not even [`git paw setup-cli`](../user-guide/cli-setup.md), whose only target is the main checkout's project-local settings file. Its **parent directory** locates a claude-family CLI's usage reports: [usage attribution](../user-guide/supervisor.md#usage-and-the-budget-guardrail) searches there first, then `CLAUDE_CONFIG_DIR`, then `~/.claude`. Only an absolute path (after `~` expansion) is used. |
| `approval_args` | no | Map from approval-level name (`"manual"`, `"accept-edits"`, `"auto"`, `"full-auto"`) to the flags appended to the launch command at that level. Consulted **before** the [built-in flag table](#workers); an unknown level key is rejected at config load with an error naming the key. |
| `session_id_args` | no | Template (containing `{{SESSION_ID}}`) for the flag(s) that assign a fresh session identifier at launch. Consulted **before** the built-in table (`claude` only); a CLI resolving neither launches unchanged, with no id recorded. |
| `resume_args` | no | Template (containing `{{SESSION_ID}}`) for the flag(s) that resume a previously assigned session. Appended on recovery when the worktree's recorded id and this CLI's resolved template are both present; a template omitting the placeholder is rejected at config load. |
| `headless_args` | no | Arguments that make the CLI run one non-interactive turn reading its prompt from stdin, used for the drive loop's [headless orchestrator hand-off](../user-guide/supervisor.md#headless-hand-off-of-judgment-calls). Consulted **before** the built-in table (`claude` → `-p`, `codex` → `exec`); a CLI resolving neither has no headless form, and the hand-off is unavailable for it. An empty string is rejected at config load, naming the key. The hand-off spawns this entry's `command` directly, not through a shell, so it must name a single program (a path or a name on `PATH`); the headless arguments and approval flags are split on whitespace, so quoted arguments are not supported there. |
| `prompt_profile` | no | Per-field overrides of the CLI's terminal-shape markers, consulted before the embedded Claude Code default, applied only to panes running this CLI. Pattern fields must be valid regular expressions: an invalid one fails the config load naming `[clis.<name>].prompt_profile.<field>`. `option_line_pattern`, `context_bloat_pattern` and `paste_buffer_pattern` must also stay within the [`grep -E` subset](../user-guide/cli-prompt-profiles.md#patterns-are-validated-when-the-configuration-loads), and no marker may be empty. `menu_cursor_glyphs` (default `"❯"`, `"›"`, `">"`) and `menu_footer_markers` (default `"enter to select"`) mark a selection menu; an empty list for either fails the load naming the field. Carries no permission policy — see [CLI Prompt-Shape Profiles](../user-guide/cli-prompt-profiles.md). |
| `mcp` | no | Boolean. Whether this CLI identity speaks MCP, selecting the MCP publish-tool form of the coordination boot block over the `broker.sh` helper form. Unset by default and omitted when the config is written back. |
| `sandbox` | no | How this CLI's workers are sandboxed: `"native"` (git-paw passes the CLI's own sandbox arguments at launch) or `"wrapper"` (`command` is your FS-sandbox wrapper; nothing is added). Unset means unsandboxed and the launch command is unchanged. Declaring a sandbox never changes the approval level. A `native` CLI is refused at launch when its approval flags — built-in row or `approval_args` override — contain a flag that turns its sandbox off (Codex `--dangerously-bypass-approvals-and-sandbox`, its `full-auto` row) or set the sandbox flag to a different value than `sandbox_args`. A full-auto launch on a CLI with no `sandbox` prints a warning. git-paw does not verify the declaration. Any other value is rejected at config load, listing the accepted values. Omitted when the config is written back. See [Sandboxed full-auto workers](../user-guide/sandbox.md#sandboxed-full-auto-workers). |
| `sandbox_args` | no | The CLI's native sandbox arguments, consulted **before** the provider family's built-in row (`codex` → `--sandbox workspace-write`; no other family has one). Passed only when `sandbox = "native"`, after `args` and before the approval flags, and left out when the approval flags already contain them verbatim. `sandbox = "native"` with neither this key nor a built-in row is rejected at config load, naming `sandbox` and `sandbox_args`. Appended verbatim, with the same trust as `approval_args`. Omitted when the config is written back. |
| `inherit_operator_config` | no | Boolean, default `false`. When `false`, every worker launch of this CLI (start, `add`, recovery, readiness relaunch) applies its provider family's [operator isolation](../user-guide/security-posture.md#what-a-worker-inherits-from-you): for the `claude` family, `env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false` before the executable and `--setting-sources project,local` after `args`, so the worker loads none of your user-level settings, hooks or plugins, writes no shared auto memory and shows no prompt suggestion. Set `true` to drop the operator-config part (`--setting-sources project,local` and the emptied `CLAUDE_CODE_PLUGIN_DIRS`), so the CLI's own config folder decides which settings, plugins and skills load; the worker-safety part (`CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` and `CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false`) still applies, so it is not the pre-v0.20.0 launch. The recommended use is a wrapper entry for a separate worker config folder — see [Customising Workers](../user-guide/customising-workers.md). Families without verified facts add nothing either way. The headless orchestrator one-shot never gets the isolation. Omitted when the config is written back. |

`settings_path` used to feed a protected-path set that the auto-approve
classifier consulted before approving a write. That classifier is retired;
the field's only effect now is locating usage reports. Agent memory isolation is carried by the
bundled skills' doctrine, and mechanically by deny rules in the agent CLI's
own settings or by the [sandbox](../user-guide/sandbox.md). See
[Agent permissions](../user-guide/supervisor.md#agent-permissions).

### `mcp` and the boot-block form

Whether a CLI receives the MCP tool form of the
[coordination boot block](../user-guide/coordination.md#mcp-tool-form) is
resolved in this order:

1. `mcp = true` or `mcp = false` on the matching `[clis.<name>]` entry;
2. otherwise the default of the CLI's provider family — the `claude`,
   `codex`, `cursor-agent` and `agy` families are MCP-capable, and a known
   CLI resolves its own family, so with no `[clis]` entries the MCP-capable
   CLIs are exactly `claude`, `codex`, `cursor-agent`, and `agy`;
3. otherwise not MCP-capable, so the `broker.sh` helper form is used.

The lookup uses the CLI **identity** (the `[clis.<name>]` key, or the
built-in / pass-through name), never the resolved `command`. That is why
`[clis.claude-oss] command = "claude"` does not inherit `claude`'s MCP form:
a variant typically reads a different config directory, which may not have
git-paw's MCP server registered. It opts in with `mcp = true`, or by declaring
`family = "claude"`; an explicit `mcp = false` still wins over the family.

> **Warning:** setting `mcp = true` for a CLI that does not have git-paw's
> MCP server registered strands the agent at boot — the boot block names
> publish tools the agent cannot call, so its very first coordination step
> fails. Register the server for that CLI first (see
> [MCP](../user-guide/mcp.md)), then opt in.

A config without an `mcp` key loads and behaves exactly as it did before the
field existed.

### Files git-paw writes

`setup-cli` adds no configuration field. It does write two files outside
`.git-paw/`, both only when you run it:

| Path | What it is |
|---|---|
| `<main checkout>/.claude/settings.local.json` | The `claude` allowlist item's only target. Merged into — every key and its order are preserved. |
| `<git-common-dir>/git-paw/cli-setup.json` | The setup record: what git-paw wrote, so `--undo` can take back exactly that. Owner-only, inside the git directory, so it can never be committed and never shows up in any worktree's `git status`. |

See [Per-CLI Setup](../user-guide/cli-setup.md).


### Via command line

```bash
# Add with absolute path
git paw add-cli my-agent /usr/local/bin/my-agent

# Add with binary name on PATH
git paw add-cli my-agent my-agent

# Add with display name
git paw add-cli my-agent my-agent --display-name "My Agent"

# Remove
git paw remove-cli my-agent
```

The `add-cli` and `remove-cli` commands modify the **global** config (see [Config File Locations](#config-file-locations)). `add-cli` stores a binary name given on the command line as its resolved absolute path.

### Listing CLIs

```bash
git paw list-clis
```

Shows both auto-detected and custom CLIs with their source:

```
NAME            SOURCE     PATH
claude          detected   /usr/local/bin/claude
codex           detected   /usr/local/bin/codex
my-agent        custom     /usr/local/bin/my-agent
```

## Presets

Presets save branch + CLI combinations for one-command launch.

### Defining presets

```toml
[presets.backend]
branches = ["feature/api", "fix/db-migration"]
cli = "claude"

[presets.full-stack]
branches = ["feature/api", "feature/ui", "feature/styles"]
cli = "agy"
```

### Using presets

```bash
git paw start --preset backend
```

This skips all interactive prompts and launches with the preset's branches and CLI.

## Agent profiles

`[profiles.<name>]` declares an **agent profile**: what an agent is for. A
`worker` profile launches a coding agent with its CLI plus the profile's own
arguments, approval level and optional role skill; a `delegate` profile runs
one headless agent at the repository root through `git paw delegate`. See the
[Agent Profiles](../user-guide/agent-profiles.md) chapter for selection order,
delegate bounds and usage attribution.

```toml
[profiles.routine]
kind = "worker"
description = "Routine implementation"
cli = "my-agent"
args = "--model small"
approval = "auto"

[profiles.explorer]
kind = "delegate"
description = "Read-only codebase sweep"
cli = "my-agent"
skill = "explorer"
timeout_seconds = 300
```

| Key | Kinds | Required | Meaning |
|---|---|---|---|
| `kind` | both | yes | `worker` or `delegate` |
| `description` | both | yes | one line (no line break), shown in the picker and `git paw delegate --list` |
| `cli` | both | yes | a detected CLI id or a `[clis.<name>]` key; checked when the profile is used |
| `args` | both | no | arguments appended right after the CLI's own `args` |
| `skill` | both | delegate: yes | role skill, resolved like any skill (repository `.agents/skills/`, user config, bundled); never `orchestrator` / `supervisor` |
| `approval` | both | no | `manual`, `accept-edits`, `auto` or `full-auto`; a worker defaults to `[workers] approval`, a delegate to `manual` and refuses `full-auto` |
| `timeout_seconds` | delegate only | no | run time limit, default `600`; `0` is refused |

The profile name must match `[A-Za-z0-9][A-Za-z0-9._-]{0,63}`. Any invalid
entry fails the load with an error naming `profiles.<name>` and the key. The
repository file replaces a user-level profile of the same name whole;
`default_profile` merges like `default_cli`.

## Specs

Configure spec file scanning for `--from-all-specs` and `--specs` mode.

```toml
[specs]
dir = "specs"         # Directory containing spec files (relative to repo root)
type = "openspec"     # "openspec" (OpenSpec changes), "markdown" (flat .md files), "speckit" (GitHub Spec Kit), or "superpowers" (obra/superpowers plans)
wave = "feature"      # Spec Kit only: how many features --from-all-specs launches at once
```

| Field | Default | Description |
|-------|---------|-------------|
| `dir` | `"specs"` | Directory to scan for spec files. Spec Kit keeps its features in `specs/<NNN-feature>/`; with `type = "speckit"` and no `dir`, the legacy `.specify/specs` is scanned only when `specs/` does not exist and it does |
| `type` | `"openspec"` | Spec backend: `"openspec"` (directory-based OpenSpec changes), `"markdown"` (flat `.md` files with YAML frontmatter), `"speckit"` ([GitHub Spec Kit](https://github.com/github/spec-kit) `specs/<feature>/`), or `"superpowers"` ([obra/superpowers](https://github.com/obra/superpowers) `docs/superpowers/plans/*.md`) |
| `wave` | `"feature"` | Spec Kit only. How many features `--from-all-specs` (and MCP `from_all_specs`) launches at once: `"feature"` takes the first feature, in directory order, with an open task, and names every other open feature on stderr as held; `"all-features"` takes the current phase of every feature. A `--specs` or picker selection is never narrowed. Other formats ignore it |

git-paw does not auto-detect the spec system from the filesystem: the `[specs]`
section is the source of truth. `git paw init` prompts you to choose the spec
system and writes this section. When `[specs]` is omitted, launching from specs
errors until you add it — or pass the `--specs-format` CLI flag, which selects
the spec system for a single launch.

See [Spec-Driven Launch](../user-guide/spec-driven-launch.md) for format details.

## Logging

Configure session output logging.

```toml
[logging]
enabled = true
```

| Field | Default | Description |
|-------|---------|-------------|
| `enabled` | `false` | Whether to write a session record for each run |
| `capture_terminal` | `true` | Whether to capture each coding agent's terminal output into the record (`false` keeps the manifest and broker events) |
| `retain_sessions` | unset | Keep only the newest N records, pruning older ones on each fresh launch; unset keeps them all. Must be at least 1 |

When enabled, each run writes a session record to `.git-paw/logs/<session>-<started>/` (owner-only), capturing terminal output with `tmux pipe-pane`. See [Session Logging](../user-guide/session-logging.md) for the record layout and privacy notes.

## Broker

Configure the HTTP broker for agent coordination. When enabled, git-paw starts a lightweight HTTP server that lets agents share status updates, artifacts, and blocked requests.

```toml
[broker]
enabled = true
port = 9200
bind = "127.0.0.1"
wave_stall_minutes = 30
```

| Field | Default | Description |
|-------|---------|-------------|
| `enabled` | `false` | Whether to start the coordination broker |
| `port` | per repository | HTTP port for the broker server. Unset, it is `9120 + (FNV-1a 64 of the main working tree's path) mod 800`, the same from every worktree of the repository; a set value is used verbatim. Set `port = 9119` to keep the pre-0.21 default |
| `bind` | `"127.0.0.1"` | Bind address -- never bind to `0.0.0.0` on shared machines |
| `wave_stall_minutes` | `30` | Minutes without wave progress after which the broker reports the wave as stalled on `GET /status`, in `git paw status`, and on the dashboard status line. "Progress" is a wave phase advancing or a branch tip moving, and nothing else — see [Wave staleness](../user-guide/coordination.md#wave-staleness). A pane visibly busy mid-response within the window also keeps the flag down. `0` disables the `stalled` flag while still reporting `idle_seconds`. Omitted → the documented default |

The default of 30 minutes sits just above the unattended drive loop's 25-minute heartbeat: the loop publishes its `[drive] heartbeat:` notice at 25 minutes and keeps running, so by the time the broker flags the wave `stalled` the orchestrator has already been told what it is waiting on. A config written before the key existed loads unchanged and gets the default.

When the broker is enabled, git-paw injects the `GIT_PAW_BROKER_URL` environment variable into each agent pane, pointing to `http://<bind>:<port>`. Agents use this URL to communicate with the broker. The bundled helper scripts prefer it over `[broker]` only when it is a loopback `http://host:port` (`127.0.0.1`, `localhost` or `[::1]`); with a non-loopback `bind` they ignore it and use the configured address (see the [CLI reference](../cli-reference.md)).

> **Warning — a non-loopback `bind` removes a protection and adds exposure.**
> The broker authenticates nothing: whoever reaches the port can read the whole
> coordination log and publish any message, including guidance that coding
> agents will act on — up to whatever their CLI's permission mode lets them
> run without asking. On the default
> loopback `bind`, git-paw checks every request's `Host` header so a web page
> cannot reach the broker by DNS rebinding. Setting `bind` to `"0.0.0.0"` or a
> LAN address **disables that check** — git-paw cannot know your network's
> names for the machine — and makes the broker reachable from the network with
> no authentication at all. It also **stops blocking DNS rebinding**: the
> `Origin` check still runs on every bind and still blocks browser writes and
> cross-origin reads, but a rebinding page is same-origin with the broker and
> its `GET`s carry no `Origin`, so it can read `/log`, `/status` and
> `/messages/*`. Only a loopback bind prevents that. Both the broker and the
> command that launches the session print a warning on stderr when you set a
> non-loopback bind. See [Security Posture](../user-guide/security-posture.md#browser-exposure--the-brokers-host-and-origin-guard).

### Filesystem watcher

The broker's filesystem watcher publishes `agent.status: working` whenever an agent's `git status` changes. By default, an agent that publishes `agent.artifact status: "committed"` and then keeps editing is re-entered into the `working` state — a file modification observed within a TTL window after the commit re-publishes `working`, so the dashboard reflects the agent's continued activity instead of sticking on `committed`.

```toml
[broker.watcher]
republish_working_ttl_seconds = 60
```

| Field | Default | Description |
|-------|---------|-------------|
| `republish_working_ttl_seconds` | `60` | Seconds after a `committed` event during which a file write re-publishes `working`. `0` disables the auto-republish (restoring the prior "committed is terminal until the agent itself republishes" behaviour). Non-zero values below `5` are clamped to `5` with a warning. |

Past the TTL window the agent is considered settled at `committed`; only an explicit `agent.status` from the agent itself transitions it out.

### Multi-repo port assignment

Repositories that leave `port` unset each get their own derived port, so sessions for several repositories run at once without configuration. When another repository's broker or another service already holds the derived port, `git paw start` steps to the next port in 9120–9919 (wrapping), trying at most 8, and records the port it bound in the session: `git paw status`, `git paw add`, the dashboard, `git paw doctor` and `GIT_PAW_BROKER_URL` all use that recorded address while the session exists. If all 8 are held, the start fails naming `[broker] port`.

A pinned port never moves. Before binding, git-paw probes the configured port and asks the listener which repository it serves (`GET /status` reports `repo_root`). A broker for *this* repository is reattached to; a broker for a *different* repository is refused:

```
port 9119 is held by a git-paw broker for another repository
(/home/you/other-repo) — set a distinct [broker] port in
.git-paw/config.toml for one of the repositories
```

Give one of the two repositories its own `port` and start again. The refusal exists because reattaching would route this repository's agents into the other repository's broker while this repository's dashboard rendered an empty, unwatched state.

**The check runs before anything is created — and before you are asked anything.** `git paw start` (including `--from-specs`, the supervised launch, and session recovery) probes the port as soon as it has read your config, ahead of the branch and CLI pickers, so you are never asked to choose for a launch that cannot proceed and a refused launch leaves no session, no panes, and no session receipt behind. That ordering matters: git-paw injects `GIT_PAW_BROKER_URL` into every agent pane, so a refusal that came only when the dashboard started would already have handed your agents the other repository's broker.

Recovering a stopped session probes the port recorded in the saved session rather than the configured one, because that is the URL the rebuilt agent panes are given — they can differ if you changed `[broker] port` after the session was saved. `--dry-run` creates nothing and never probes.

`git paw status` and `git paw doctor` use the same repository-aware probe, so neither reports a neighbouring repository's broker as your session's own:

```
Broker:  http://127.0.0.1:9119 (held by another repository's git-paw broker)
```

```
⚠ broker          enabled — 127.0.0.1:9119 (pinned port) is held by another repository's git-paw broker
                  → set a distinct `[broker] port` in .git-paw/config.toml for one of the repositories
```

A variant of the message appears when the port holder does not report a repository at all:

```
port 9119 is held by a git-paw broker for another repository (it does not
report which — an older git-paw broker may be holding the port) — set a
distinct [broker] port in .git-paw/config.toml for one of the repositories
```

An unknown owner is never assumed to be yours. This is what you see when a session launched by an older git-paw is still running on the port — stop that session, or move this one to a different port.

A port held by something that is not git-paw at all reports the separate `port ... is already in use by another process` error.

Each session also keeps its own broker log, `<session_name>.broker.log`, so two repositories never write to — or purge — the same file. A session saved by an earlier git-paw recorded a single shared `broker.log`; that recorded path stays authoritative for both the broker and `purge` until the session is resumed or recovered, which migrates it to the per-session name.

See [Agent Coordination](../user-guide/coordination.md) for usage details.

## Coordinated mode

Coordinated mode runs the broker and the agents' coordination boot prompts
(plus the opt-in [dashboard](#dashboard)), with your own agent session as the
**orchestrator**. Its
configuration lives in three version-2 tables, each with its own sub-tables,
plus the top-level [`default_mode`](#default_mode) key:

| Table | What it configures |
|---|---|
| [`[orchestrator]`](#orchestrator) | How git-paw invokes and nudges the orchestrator: its CLI, its own approval level, the commit nudge, auto-revert |
| [`[orchestrator.gates]`](#orchestratorgates) | The gate commands the orchestrator runs while verifying a branch |
| [`[orchestrator.escalation]`](#orchestratorescalation) | The headless hand-off of judgment calls |
| [`[workers]`](#workers) | Policy for the worker panes: approval level and branch guard |
| [`[workers.tell]`](#workerstell) | Routing your prompts to a worker through the orchestrator (`/tell`) |
| [`[drive]`](#drive) | git-paw's own machinery: approvals log, branch refresh, stuck detection, budget caps |
| [`[drive.correction]`](#drivecorrection) | The unattended correction loop |
| [`[drive.conflict]`](#driveconflict) | The broker's conflict detector |
| [`[drive.learnings]`](#drivelearnings) | Learnings mode |

All of them are optional, and every key has a default. A file written before
version 2 keeps these settings in one `[supervisor]` table; git-paw still reads
it — see [Migrating from `[supervisor]`](#migrating-from-supervisor).

The three tables **merge across files as one unit**: if the repository's
`.git-paw/config.toml` sets any of `[orchestrator]`, `[workers]` or `[drive]`
(or any of their sub-tables), the global file's three tables are ignored
entirely; otherwise the global file's tables apply. The two approvals are the
exception: `[workers] approval` and `[orchestrator] approval` each merge per
value, so the repository's value wins when it sets one and the global value
applies when it does not — an unset approval never overrides a set one.
`default_mode` merges like any other top-level key — see
[Merging Rules](#merging-rules).

```toml
version = 2
default_mode = "coordinated"

[orchestrator]
cli = "claude"
approval = "full-auto"
verify_on_commit_nudge = true

[orchestrator.gates]
test_command = "just check"
lint_command = "cargo clippy -- -D warnings"
build_command = "cargo build"
fmt_check_command = "cargo fmt --check"
doc_build_command = "mdbook build docs/"
doc_tool_command = "cargo doc --no-deps"
spec_validate_command = "openspec validate {{CHANGE_ID}} --strict"
security_audit_command = "cargo audit"

[workers]
approval = "auto"
strict_branch_guard = true

[drive]
manual_approvals_log = true
no_progress_window_seconds = 1500
context_bloat_threshold_k = 250
blocked_on_orchestrator_window_seconds = 900
branch_refresh = false
```

### Orchestrator

`[orchestrator]` describes the orchestrator — your own agent session outside
tmux. No pane runs it, so none of these keys changes a pane command.

| Field | Default | Description |
|-------|---------|-------------|
| `cli` | (uses `default_cli`) | The orchestrator's CLI, named in its context (`.git-paw/AGENTS.local.md`); no pane runs it, and no orchestrator CLI is needed to launch. Also the workers' last CLI fallback (`--cli` > `default_cli` > `[orchestrator] cli`) |
| `approval` | (unset) | The orchestrator's **own** permission level: `"manual"`, `"accept-edits"`, `"auto"` or `"full-auto"`, distinct from [`[workers] approval`](#workers). It is the approval level of the drive loop's [headless orchestrator invocations](../user-guide/supervisor.md#headless-hand-off-of-judgment-calls), whose flags resolve for `(cli, approval)` and fall back to `[workers] approval` when unset. `full-auto` on a CLI with no flag row and no `approval_args` override warns and runs the invocation without flags. Workers resolve from `[workers] approval` alone |
| `verify_on_commit_nudge` | `true` | When on, the broker posts an `orchestrator.verify-now` message to the orchestrator's inbox (`/messages/orchestrator`) on every `agent.artifact { status: "committed" }`, so the orchestrator verifies each commit promptly on an explicit event instead of batching. Set `false` to fall back to sweep-cadence verification |
| `auto_revert` | `false` | Used by [opsx role gating](#opsx-role-gating) in `block` mode: when `true`, the orchestrator reverts a coding agent's archive commit without first confirming with you. Default off — a revert always asks first |

### `[orchestrator.gates]`

The eight gate commands feed the orchestrator skill's five verification gates
(testing, regression analysis, spec audit, doc audit, security audit).

| Field | Default | Description |
|-------|---------|-------------|
| `test_command` | (none) | Test runner — gate 1 (e.g. `"just check"`, `"cargo test"`, `"npm test"`, `"pytest"`). Also read by `sweep.sh` (see [Script-read keys](#script-read-keys)) |
| `lint_command` | (none) | Lint check — gate 1 (e.g. `"cargo clippy -- -D warnings"`, `"npm run lint"`, `"ruff check ."`, `"golangci-lint run"`) |
| `build_command` | (none) | Compile step — gate 1 when build is distinct from test (e.g. `"cargo build"`, `"npm run build"`, `"mvn package"`, `"go build ./..."`) |
| `fmt_check_command` | (none) | Formatter check — gate 1 (e.g. `"cargo fmt --check"`, `"prettier --check ."`, `"gofmt -l ."`, `"black --check ."`) |
| `doc_build_command` | (none) | Documentation build — gate 4 (e.g. `"mdbook build docs/"`, `"sphinx-build"`, `"mkdocs build"`) |
| `doc_tool_command` | (none) | API-doc generator — distinct from `doc_build_command`; gates the per-language extractor for changed public items (e.g. `"cargo doc --no-deps"`, `"sphinx-build -W docs docs/_build"`, `"javadoc"`, `"npx typedoc"`, `"go doc"`). Renders empty (not `(not configured)`) when unset so the surrounding prose reads naturally |
| `spec_validate_command` | (none) | Spec validator — gate 3 (e.g. `"openspec validate {{CHANGE_ID}} --strict"` for OpenSpec). `{{CHANGE_ID}}` is substituted by the orchestrator at verification time with the change name being audited; it is **not** expanded at config load |
| `security_audit_command` | (none) | Security audit tooling — gate 5 (e.g. `"cargo audit"`, `"npm audit"`, `"bandit -r ."`, `"gosec ./..."`) |

**Gate-command templating.** For each key set in this table, the orchestrator
skill substitutes the matching `{{...}}` placeholder at session boot and the
orchestrator runs the literal command during that gate. For each key
**omitted**, the placeholder renders as `(not configured)` and the orchestrator
skips that tooling step — the gate's manual review still applies (e.g. the
OWASP-category diff scan for the security gate, the spec scenario coverage
check for the spec gate). A config that names only some of the keys still
works; it just runs a less-rigorous verification cycle until the keys are
filled in. To explicitly opt out of a single gate's tooling, set the field to
`"(not configured)"` verbatim — the orchestrator recognises that as the same
skip token. `git paw doctor` checks each configured command's binary in its
**Coordination** group.

### `[orchestrator.escalation]`

The `[orchestrator.escalation]` table controls whether the `--unattended` drive
loop hands a judgment call — an ambiguous question, a merge decision or a
correction-exhausted branch, never a permission prompt — to a one-shot,
non-interactive run of the orchestrator CLI. See
[Coordinated mode § Headless hand-off of judgment calls](../user-guide/supervisor.md#headless-hand-off-of-judgment-calls).

```toml
[orchestrator.escalation]
enabled = true
timeout_seconds = 1800
```

| Field | Default | Description |
|-------|---------|-------------|
| `enabled` | `true` | Whether to hand judgment calls to a headless one-shot when one resolves (`[orchestrator] cli`, else `default_cli`, with a [`headless_args`](#custom-clis) form). `false` keeps the broker-only path — set it when you drive the session from your own interactive orchestrator. |
| `timeout_seconds` | `1800` | Upper bound on one invocation; on expiry its whole process group is killed and the outcome recorded as `timeout`. Must be a positive integer — `0` is a config error naming the key. |

The table is optional: a config without it loads with both defaults. The
invocation's permission level is [`[orchestrator] approval`](#orchestrator)
(falling back to `[workers] approval`).

### Workers

`[workers]` is the policy applied to the worker panes and their branches.

| Field | Default | Description |
|-------|---------|-------------|
| `approval` | `"auto"` | Permission level for the workers (coding agents): `"manual"`, `"accept-edits"`, `"auto"` or `"full-auto"`. `"auto"` is the default in every configuration version and with no configuration file |
| `strict_branch_guard` | `true` | When `true`, a per-worktree **pre-commit** hook refuses any commit whose checked-out branch differs from the branch the worktree was created for, blocking cross-worktree contamination (linked worktrees share `.git/refs`, so a stray `cd` can otherwise advance the wrong branch). Set `false` to disable *enforcement* — the **post-commit** hook still publishes an `agent.feedback` + `agent.learning` record when it detects a mismatch (detection without enforcement) |
| `resume_nudge` | `true` | When `true`, a worker that recovery resumes gets a short message once its pane is ready, telling it the session was restarted and to carry on; after a host sleep in an `--unattended` run, an idle worker gets a similar wake message. Set `false` to send neither. A worker that recovery starts fresh gets its launch prompt either way. See [Session lifecycle § What a recovered worker is sent](../user-guide/session-lifecycle.md#what-a-recovered-worker-is-sent) |
| `resume_message` | the bundled text | The message a resumed worker receives in place of the bundled one, for example `"carry on"` |

**Approval flag resolution.** When composing a pane's launch command, git-paw
resolves the permission flags for a `(CLI, level)` pair in order: (1) the
per-CLI [`[clis.<name>] approval_args`](#custom-clis) override, (2) the
built-in table below, (3) no flags. Worker panes always resolve at
`[workers] approval`; no pane resolves at `[orchestrator] approval` — only the
drive loop's headless orchestrator invocation does. This resolution applies on
**every** launch path that spawns a worker CLI — coordinated mode, a bare
`git paw start`, a bare `--specs` / `--from-all-specs` launch, and `git paw
add` alike. A launch with no `[workers]` table at all still resolves the
approval against its default (`"auto"`).

| CLI | `manual` | `accept-edits` | `auto` | `full-auto` |
|-----|----------|----------------|--------|-------------|
| `claude` | (none) | `--permission-mode acceptEdits` | `--permission-mode auto` | `--dangerously-skip-permissions` |
| `codex` | (none) | `--sandbox workspace-write` | `--sandbox workspace-write` | `--dangerously-bypass-approvals-and-sandbox` |
| `agy` | (none) | (none) | (none) | `--dangerously-skip-permissions` |
| `qwen` | (none) | (none) | (none) | `--yolo` |

Any other CLI resolves to no flags at every level — use `approval_args` to
supply native flags for CLIs not in the table. A level never borrows another
level's row: `qwen` at `auto` launches no flags although its `full-auto` row
is `--yolo`.

**Approval levels**, from narrowest to widest:

| Level | Behavior |
|-------|----------|
| `manual` | No flags: the CLI's own default permission mode. Agents prompt for every action (safest, slowest) |
| `accept-edits` | The CLI's mode that applies file edits without a prompt; every other action its own rules do not allow still prompts. For Claude, `--permission-mode acceptEdits`. This is exactly what `auto` launched before 0.21.0 |
| `auto` | **The default.** The CLI's own automatic permission mode, in which the agent CLI — not git-paw — decides each action. For Claude, `--permission-mode auto` (Claude Code's auto mode). Wider than `accept-edits`, and **not a sandbox**. A family with no such mode launches no flags here; set `approval_args` for it |
| `full-auto` | The CLI's no-prompt mode (agents run unattended); it belongs inside a [sandbox](../user-guide/sandbox.md) |

If the CLI's auto mode is unavailable to your account or model, the CLI can
start in another mode without saying so. For a Claude worker at `auto`,
`git paw start` and `git paw add` read the mode on its status line once it is
ready, and fail when it shows another mode: start stops the session it
created, add removes only the agent it added, and the `error:` line names the
worker, the mode it got and this setting. Set `approval = "accept-edits"` or
`"manual"`, or enable auto mode for your account or model (check Claude
Code's `disableAutoMode` setting), then re-run. Recovering a stopped session
runs the same check; restarting a paused one keeps a wrong-mode worker's
prompt held and warns. A screen that shows no mode within the launch's
20-second wait, shared by all its workers, only warns. `git paw doctor` does not check this:
it never invokes the CLI.

**`auto` in a version-1 file.** In a file with no `version` (version 1),
`"auto"` means what is now called `accept-edits`, so an explicit version-1
`"auto"` keeps launching exactly what it launched before: `agent_approval`,
`[supervisor] approval`, `[profiles.<name>] approval` and an `approval_args`
key `auto` all load as `accept-edits`, with one warning per file naming each
path. An `approval_args` key `auto` is **copied** to `accept-edits`, keeping
the `auto` key, so the override still reaches workers that wrote `"auto"` (now
`accept-edits`) and workers left at the default (now `auto`), and every
version-1 launch stays byte-identical. Only a value the file writes is
rewritten: a file that sets no worker approval gets the default `auto`,
whatever its version. An unset approval in one file never overrides a set
one in another, even when that file has coordination tables of its own.

> **Upgrading to 0.21.0.** A configuration that sets no worker approval moves
> Claude workers from `acceptEdits` to Claude's auto mode (Codex, `agy` and
> `qwen` launch the same flags as before). To keep the old behaviour, set
> `[workers] approval = "accept-edits"`, or `[supervisor] agent_approval =
> "accept-edits"` in a version-1 file. `git paw start --dry-run` prints each
> worker's level and flags, and `git paw doctor` lists every level per CLI.

These resolved flags are git-paw's only **automatic** influence on what an
agent runs without a prompt. git-paw approves no prompt itself: anything the
chosen mode leaves prompting is escalated for a human decision under
`--unattended`, and answered only by an explicit `sweep.sh approve`.

One further influence exists, and only because you ask for it:
[`git paw setup-cli <CLI> --allowlist`](../user-guide/cli-setup.md) writes
path-scoped allow rules for git-paw's own helper scripts into the agent CLI's
settings. Running that command is the consent — no launch, recovery, drive
loop, dashboard or MCP tool ever applies it, it prints its plan before
writing, and `--undo` removes exactly what it added. Those rules are then the
**CLI's** rules, enforced by the CLI's own permission system; git-paw still
decides nothing about any prompt. See
[Agent permissions](../user-guide/supervisor.md#agent-permissions).

### `[workers.tell]`

The `[workers.tell]` table tunes the `/agents` and `/tell` commands you type to
the orchestrator to route prompts to individual workers (see
[Routing through the orchestrator](../user-guide/supervisor.md#routing-through-the-orchestrator)).

```toml
[workers.tell]
mode = "feedback"
inventory_max_age_seconds = 60
```

| Field | Default | Description |
|-------|---------|-------------|
| `mode` | `"feedback"` | Default delivery channel for `/tell`. `"feedback"` queues an `agent.feedback` the target picks up on its next inbox poll (safe for mixed-mode sessions). `"send-keys"` types the prompt straight into the target's input with `sweep.sh tell`, which verifies it submitted — used only when the target is in accept-edits mode, otherwise `/tell` falls back to `feedback` and prints a note. |
| `inventory_max_age_seconds` | `60` | How stale the cached `/agents` inventory may be before `/tell`/`/agents` re-poll the broker. Lower it for tighter freshness at the cost of more frequent polling. |

The table is fully optional; without it both defaults apply.

### Drive

`[drive]` configures git-paw's own coordination machinery: the `--unattended`
drive loop and the stuck detection the bundled `sweep.sh` performs.

| Field | Default | Description |
|-------|---------|-------------|
| `manual_approvals_log` | `true` | When `true`, every live permission prompt the `--unattended` drive loop escalates for a human decision is appended to `.git-paw/sessions/<session>.manual-approvals.jsonl` and surfaced via [`git paw approvals`](../cli-reference.md). Applies to `--unattended` runs only — an attended session runs no drive loop and records nothing. On a pattern's first sighting a `permission_pattern` learning is also emitted (when `[drive.learnings] enabled = true`). Set `false` to suppress both the log writes and the learnings emission; the opt-out affects writes only, so `git paw approvals` still reads any pre-existing log |
| `branch_refresh` | `false` | When `true`, the [unattended drive loop](../user-guide/supervisor.md#unattended-mode---unattended) rebases an idle, clean worker branch onto the default branch after a successful merge — see [Branch refresh](../user-guide/supervisor.md#branch-refresh-opt-in) for the full precondition gate list. Default off: history is rewritten under a live agent only on explicit opt-in |
| `no_progress_window_seconds` | `1500` (~25 min) | Read by `.git-paw/skills/orchestrator/scripts/sweep.sh`: an agent is flagged `no-progress` when BOTH its completed-task-checkbox count AND its branch commit count stay unchanged for this many seconds. Set longer to tolerate long build/research steps, shorter to nudge sooner. Omitted → the documented default |
| `context_bloat_threshold_k` | `250` (thousand tokens) | Read by `.git-paw/skills/orchestrator/scripts/sweep.sh`: when an agent's pane shows a `/clear to save <N>k tokens` hint whose `N` meets or exceeds this value, the agent is proactively flagged `context-bloat` so the orchestrator can pre-empt the eventual freeze. Omitted → the documented default |
| `blocked_on_orchestrator_window_seconds` | `900` (~15 min) | Read by `.git-paw/skills/orchestrator/scripts/sweep.sh`: an agent whose latest unanswered `agent.blocked` names the orchestrator as the blocker is flagged `blocked-on-orchestrator` once it has waited longer than this window, forcing the orchestrator to answer. Omitted → the documented default |
| `wake_gap_seconds` | `120` | The `--unattended` drive loop treats the wall clock running ahead of its sleep-pausing clock by more than this many seconds between two ticks as a host sleep, then relaunches exited workers, nudges idle ones and escalates busy ones to the orchestrator. `0` turns the check off. See [Session lifecycle § After the computer sleeps](../user-guide/session-lifecycle.md#after-the-computer-sleeps) |
| `committed_idle_seconds` | `300` | The `--unattended` drive loop nudges a worker once when its broker status is `committed`, it has no modified files, its input box is idle and empty, and its branch tip has not moved for this many seconds: the nudge asks it to publish `done` if its work is finished, and a `committed-idle` escalation is recorded for the orchestrator. The loop never publishes `done` for a worker. `0` turns the check off; a negative value fails config validation |
| `budget_max_tokens`, `budget_max_cost`, `budget_on_exhausted` | none / none / `"escalate"` | See [Budget caps](#budget-caps) |

#### Budget caps

Optional `[drive]` keys cap what an `--unattended` run spends, measured over
the usage git-paw can attribute: each worker's session and each headless
hand-off it started. Your own session is never included. See
[Coordinated mode § Usage and the budget guardrail](../user-guide/supervisor.md#usage-and-the-budget-guardrail).

```toml
[drive]
budget_max_tokens = 300000000   # input + output + cache-read + cache-write tokens
budget_max_cost = 25.0          # in the currency the agent CLI reports
budget_on_exhausted = "escalate"  # or "abandon"
```

| Field | Default | Description |
|-------|---------|-------------|
| `budget_max_tokens` | none (no cap) | `input + output + cache-read + cache-write` tokens across the attributed usage. `git paw status --json` reports `usage_total.tokens` with the same formula, but over the current workers only; the drive loop's cap also keeps the spend of removed workers and of its headless runs. Cache reads dominate real usage (one worker's task can read tens of millions of cached tokens), so size the cap from a past run's `usage_total.tokens`. Must be a positive integer — `0` or a negative value is a config error naming the key. |
| `budget_max_cost` | none (no cap) | Cost in the currency the agent CLI's own cost figure uses. git-paw ships no price table, so this cap is evaluated only when every worker CLI reports a cost. Claude Code reports none, so for a Claude fleet the cap can never fire: `git paw doctor` warns, and the loop escalates once at start. Must be a positive number — `0` or a negative value is a config error naming the key. |
| `budget_on_exhausted` | `"escalate"` | What a breach does to the run: `"escalate"` keeps sweeping until another exit condition; `"abandon"` exits with outcome `budget-exhausted` and a non-zero status. Independent of [`[drive.correction] on_exhausted`](#correction-loop-tuning). Any other value is a config error naming the accepted set. |

On the first breach the loop records one `budget-exhausted` escalation and
stops every spend it initiates — nudges, re-engagement and correction text,
headless hand-offs, and branch refreshes with their notifications. A human's
text already typed into a pane is still submitted. It never interrupts or
kills a worker. The keys are omitted on save when absent.

### Correction loop tuning

The `[drive.correction]` table governs the self-healing correction cycle
the `--unattended` drive loop runs when a verification gate fails: instead of
publishing `agent.feedback` into an inbox a blocked worker never polls, the
loop injects the gate-tagged feedback straight into the worker's pane and
re-verifies. See
[Coordinated mode § Unattended correction loop](../user-guide/supervisor.md#unattended-correction-loop)
for the runtime walkthrough.

```toml
[drive.correction]
auto_loopback = true       # default false — opt in to enable the loop
max_cycles = 5
on_exhausted = "escalate"  # "escalate" (default) | "abandon"
escalate_after_cycles = 3
gate_tags = ["testing", "regression", "spec audit", "doc audit", "security audit", "scope"]
```

| Field | Default | Description |
|-------|---------|-------------|
| `auto_loopback` | `false` | Whether a failing gate automatically re-engages the worker's pane with that gate's feedback. **Off by default** so an existing unattended setup behaves identically after an upgrade; the recommended config above turns it on. When `false`, the feedback is published exactly as before and no keystrokes are sent. |
| `max_cycles` | `5` | Verify↔fix rounds the loop drives for one branch before giving up and applying `on_exhausted`. A branch that passes its gate leaves the cycle early and its counter resets. Must be a positive integer — `0` is a config error; to turn the loop off set `auto_loopback = false`. |
| `on_exhausted` | `"escalate"` | What to do with a branch that reaches `max_cycles`. `"escalate"` flags it to the orchestrator/human as unrecoverable; `"abandon"` marks it failed and leaves it un-corrected without an escalation. Neither re-engages the branch again. A budget breach has its own policy, [`budget_on_exhausted`](#budget-caps). Any other value is a config error naming the accepted set. |
| `escalate_after_cycles` | `3` | Cycle count at which a slow-converging worker is flagged **once**, as an early heads-up, while re-engagement continues to `max_cycles`. No distinct early flag is emitted when this is greater than or equal to `max_cycles`. Must be a positive integer — `0` is a config error; to suppress the flag, set it to `max_cycles` or higher. |
| `gate_tags` | `["testing", "regression", "spec audit", "doc audit", "security audit", "scope"]` | Gate names recognised as a `[<gate>]` prefix on an orchestrator `agent.feedback` error line; only a matching tag (case-insensitive) counts as a failing gate verdict that starts a correction cycle. The default reproduces git-paw's own five-gate framework plus `scope` exactly. A consumer whose review process names different gates lists them here instead — the correction *loop* itself is unaffected, only the tag vocabulary it recognises. Must be non-empty; an empty list is a config error (it would silently disable the loop even with `auto_loopback = true` — set `auto_loopback = false` instead). |

The `[drive.correction]` table is fully optional; without it every field takes
the default above — and because `auto_loopback` defaults to `false`, the loop
stays off. Cycle counts live in the drive loop's in-process state and are
**not persisted**: restarting the drive loop resets every branch's budget.

When `[drive.learnings] enabled = true`, a branch that exhausts its budget also
appends a `correction_exhausted` learning carrying the branch, the worker CLI,
and the cycle count — the signal that tells you a worker's model tier is
under-powered for a class of task. With learnings disabled, nothing is
recorded.

### Conflict detector tuning

In coordinated mode, the broker runs an in-process conflict detector that
auto-emits `agent.feedback` (and optionally `agent.question`) on forward,
in-flight, and ownership conflicts. See
[Agent Coordination § Automatic Conflict Detection](../user-guide/coordination.md#automatic-conflict-detection-v050) for the runtime semantics; the table below
documents the configuration surface.

```toml
[drive.conflict]
window_seconds = 120
warn_on_intent_overlap = true
escalate_on_violation = true
```

| Field | Default | Description |
|-------|---------|-------------|
| `window_seconds` | `120` | Seconds the detector waits before escalating an unresolved in-flight conflict to the orchestrator's inbox via `agent.question`. |
| `warn_on_intent_overlap` | `true` | Master switch for forward-conflict feedback. When `false`, two agents declaring overlapping `agent.intent` files no longer trigger `agent.feedback`, but the intent tracker still records them (so in-flight and ownership detection continue to work). |
| `escalate_on_violation` | `true` | Whether ownership violations escalate to the orchestrator's inbox. When `false`, the violator still receives `agent.feedback`, but no follow-up `agent.question` lands in the orchestrator's inbox. |

The `[drive.conflict]` table is fully optional; without it every field takes
the default above. A bare session runs no detector — no auto-emitted warnings
fire regardless of the values here.

### Learnings mode tuning

In coordinated mode, `[drive.learnings] enabled = true` (default `false`)
activates the learnings subsystem. Entries are appended to
`.git-paw/session-learnings.md` covering the four deterministic categories
(conflict events, where agents got stuck, recovery cycles, permission patterns
— see [Learnings](../user-guide/learnings.md)). The other two keys tune the
flush cadence and the broker copy.

```toml
[drive.learnings]
enabled = true
flush_interval_seconds = 60
broker_publish = "auto"
```

| Field | Default | Description |
|-------|---------|-------------|
| `enabled` | `false` | Master switch: when `true` (and the broker is enabled), the session's friction signals are appended to `.git-paw/session-learnings.md`. |
| `flush_interval_seconds` | `60` | How often the learnings aggregator flushes accumulated entries from memory to `.git-paw/session-learnings.md`. The file is append-only across sessions; a longer interval batches more entries per write. |
| `broker_publish` | `"auto"` | Whether flushed entries are *also* published to the broker as `agent.learning` messages. `"auto"` follows `[broker] enabled` (publish when the broker is running, file-only when it is not); `"force_off"` keeps file-only output even with an active broker. The Markdown file is written either way. |

There are **no configuration fields for the qualitative signals**
(`recurring_failure_shape`, `doc_gap`, `adr_drift`, `scope_mistake`,
`tooling_friction`). Their detection thresholds live in the orchestrator skill
prose, not in `[drive.learnings]` — to tune how readily the orchestrator
publishes a category, edit your local copy of the orchestrator skill rather
than a config value. The orchestrator publishes each qualitative learning
through the bundled `.git-paw/skills/orchestrator/scripts/sweep.sh learn`
helper, so no broad `curl` allowlist grant is required.

See the [Learnings Mode chapter](../user-guide/learnings.md) for the
category-by-category walkthrough, the output-file format, and how to consume
learnings programmatically via the `agent.learning` broker variant and the
MCP `get_learnings()` tool.

## Migrating from `[supervisor]`

Config version 1 kept every coordinated-mode setting in one `[supervisor]`
table. Version 2 splits it into `default_mode`, `[orchestrator]`, `[workers]`
and `[drive]`. A version-1 file keeps working:

- **It is migrated in memory, never rewritten on load.** Loading reads each
  version-1 key at its version-2 path below; the file on disk is not touched.
  Only `git paw config migrate` rewrites it, when you ask (see
  [Upgrading a version-1 file](#upgrading-a-version-1-file)).
- **It warns once per key family.** Each file prints one deprecation warning
  per process for each family it uses — `default_mode`, `[orchestrator]`,
  `[orchestrator.gates]`, `[workers]` and `[drive]` — naming every version-1
  key found and its version-2 path. Warnings go to stderr and never change the
  exit code.
- **An old key next to its new spelling is an error.** A file that sets both,
  say, `[supervisor] test_command` and `[orchestrator.gates] test_command`
  fails to load naming both; keep only the version-2 one. Unrelated old and
  new keys may share a file.
- **`version = 2` with a `[supervisor]` table is an error.** Move its keys
  first, then declare the version.
- `git paw config check` lists each version-1 key in a file with its version-2
  name, and `git paw doctor` shows the same findings; both point at
  `git paw config migrate`.
- `git paw add-cli` / `git paw remove-cli` rewrite the global file they edit
  with the version-2 names and print one line saying so, naming each
  version-1 `"auto"` they wrote as `"accept-edits"`; an unset worker approval
  stays unset. `git paw init` never rewrites a `[supervisor]` table and leaves
  such a file unversioned. It also leaves unversioned a file that writes the
  version-1 approval value `"auto"`, because stamping `version = 2` on it would
  widen that `accept-edits` to `auto`.

| Version-1 path | Version-2 path |
|---|---|
| `[supervisor] enabled` | `default_mode` |
| `[supervisor] cli` | `[orchestrator] cli` |
| `[supervisor] approval` | `[orchestrator] approval` |
| `[supervisor] verify_on_commit_nudge` | `[orchestrator] verify_on_commit_nudge` |
| `[supervisor] auto_revert` | `[orchestrator] auto_revert` |
| `[supervisor.escalation]` | `[orchestrator.escalation]` |
| `[supervisor] test_command` | `[orchestrator.gates] test_command` |
| `[supervisor] lint_command` | `[orchestrator.gates] lint_command` |
| `[supervisor] build_command` | `[orchestrator.gates] build_command` |
| `[supervisor] doc_build_command` | `[orchestrator.gates] doc_build_command` |
| `[supervisor] doc_tool_command` | `[orchestrator.gates] doc_tool_command` |
| `[supervisor] spec_validate_command` | `[orchestrator.gates] spec_validate_command` |
| `[supervisor] fmt_check_command` | `[orchestrator.gates] fmt_check_command` |
| `[supervisor] security_audit_command` | `[orchestrator.gates] security_audit_command` |
| `[supervisor] agent_approval` | `[workers] approval` |
| `[supervisor] strict_branch_guard` | `[workers] strict_branch_guard` |
| `[supervisor.tell]` | `[workers.tell]` |
| `[supervisor.auto_approve]` | dropped — deprecated 0.17.0, no effect |
| `[supervisor.common_dev_allowlist]` | dropped — deprecated 0.17.0, no effect |
| `[supervisor.correction]` | `[drive.correction]` |
| `[supervisor.conflict]` | `[drive.conflict]` |
| `[supervisor] learnings` | `[drive.learnings] enabled` |
| `[supervisor.learnings_config] flush_interval_seconds` | `[drive.learnings] flush_interval_seconds` |
| `[supervisor.learnings_config] broker_publish` | `[drive.learnings] broker_publish` |
| `[supervisor] manual_approvals_log` | `[drive] manual_approvals_log` |
| `[supervisor] branch_refresh` | `[drive] branch_refresh` |
| `[supervisor] no_progress_window_seconds` | `[drive] no_progress_window_seconds` |
| `[supervisor] context_bloat_threshold_k` | `[drive] context_bloat_threshold_k` |
| `[supervisor] budget_max_tokens` | `[drive] budget_max_tokens` |
| `[supervisor] budget_max_cost` | `[drive] budget_max_cost` |
| `[supervisor] budget_on_exhausted` | `[drive] budget_on_exhausted` |
| `[supervisor] blocked_on_supervisor_window_seconds` | `[drive] blocked_on_orchestrator_window_seconds` |

A sub-table row moves the whole table with its keys unchanged.

### Upgrading a version-1 file

`git paw config migrate` rewrites a version-1 file with every row of the table
above, keeping its comments and layout, so it stops warning on load:

1. Preview the change. Nothing is written:

   ```bash
   git paw config migrate --dry-run
   ```

2. Rewrite the repository's `.git-paw/config.toml`:

   ```bash
   git paw config migrate
   ```

3. Rewrite the user-level file the same way, naming it with `--path`:

   ```bash
   git paw config migrate --path ~/.config/git-paw/config.toml
   ```

   On macOS the file is `~/Library/Application Support/git-paw/config.toml`.

The rewritten file loads to the same configuration, including the `"auto"`
and dashboard rules below. A file that sets a version-1 key together with its
version-2 key is refused, with nothing written: keep one of the two, then run
the command again. A second run reports that the file is already version 2.
See [`git paw config migrate`](../cli-reference.md#git-paw-config-migrate)
for the output and exit codes.

### Version-1 configs keep their dashboard

Before `[dashboard] enabled` existed, every session that ran the broker had a
dashboard. So a version-1 file (no `version` key) that sets
`[broker] enabled = true` or contains any `[dashboard]` table is read with
`[dashboard] enabled = true`, unless it sets `enabled` itself. Like the rest
of the migration, this happens in memory and leaves the file untouched. A file
that declares `version = 2` is read as written: without `[dashboard] enabled`
it has no dashboard.

A version-1 file that enables the supervisor but not the broker
(`[supervisor] enabled = true` with no `[broker] enabled = true`) gets no
dashboard pane: earlier releases opened one that only showed "broker
unreachable". To get the dashboard, enable the broker and the dashboard
(`[dashboard] enabled = true` in a version-2 file, or `git paw start --dashboard`).

When git-paw stamps such a file, it writes the key so the file keeps its
meaning: `git paw init`'s `version = 2` backfill, the `git paw add-cli` /
`git paw remove-cli` rewrite and `git paw config migrate` add
`[dashboard] enabled = true` (under the existing `[dashboard]` header, or as a
new table).

| Version-1 file | Read as |
|---|---|
| `[broker] enabled = true`, no `[dashboard]` table | `[dashboard] enabled = true` |
| any `[dashboard]` table, e.g. `[dashboard.broker_log] height_lines = 30` | `[dashboard] enabled = true`, other keys kept |
| `[broker] enabled = true` and `[dashboard] enabled = false` | no dashboard (the explicit value wins) |
| neither `[broker] enabled = true` nor a `[dashboard]` table | no `[dashboard]` table |

One value changes meaning as well as place: the approval value `"auto"` — at
`agent_approval`, `[supervisor] approval` or `[profiles.<name>] approval` —
loads as `"accept-edits"` in a version-1 file, and an `approval_args` key
`auto` is copied to `accept-edits` so its override applies at both levels
(see [Workers](#workers)). The file warns once, naming each path.
`[supervisor] enabled = true` becomes `default_mode = "coordinated"` and
`enabled = false` becomes `default_mode = "bare"`; a `[supervisor]` table
without `enabled` also means `default_mode = "bare"`. Every key keeps its
meaning, type and default at its new path.

A version-1 file:

```toml
[supervisor]
enabled = true
cli = "claude"
test_command = "just check"
agent_approval = "auto"
learnings = true

[supervisor.conflict]
window_seconds = 300
```

is read as this version-2 file:

```toml
version = 2
default_mode = "coordinated"

[orchestrator]
cli = "claude"

[orchestrator.gates]
test_command = "just check"

[workers]
approval = "auto"

[drive.learnings]
enabled = true

[drive.conflict]
window_seconds = 300
```

### Deprecated auto-approval tables

`[supervisor.auto_approve]` and `[supervisor.common_dev_allowlist]` were
**deprecated in 0.17.0 and have no effect.** They configured a git-paw command
classifier that decided an agent's command was safe and then answered the
permission prompt for it. That classifier is retired: three successive security
reviews each found new command shapes it wrongly called safe, and each fix
opened the next hole. git-paw now makes no safety judgement about an agent's
command and approves no permission prompt.

Version 2 has no spelling for either table: the migration **drops** them rather
than moving them under `[workers]`. A version-1 file that declares them still
loads, so nothing breaks. But:

- none of their values is consulted by anything;
- each configuration file that declares either table prints **one deprecation
  warning per process**, naming the tables it found, on stderr;
- git-paw never writes either table: `git paw init` does not seed them, and an
  `add-cli` / `remove-cli` rewrite of the global file drops them and names them
  in its one-line notice. No other file is rewritten to drop them.

```toml
# Deprecated — parsed from a version-1 file, warned about, and ignored.
[supervisor.auto_approve]
enabled = true
safe_commands = ["just lint", "just test"]
stall_threshold_seconds = 30
approval_level = "safe"
approve_worktree_writes = true

[supervisor.common_dev_allowlist]
enabled = true
stacks = ["rust"]
extra = ["just check"]
```

Delete them whenever convenient. A configuration that git-paw v0.16.0 saved may
carry a `[supervisor.common_dev_allowlist]` table you never wrote by hand; it
will warn until you remove it.

**What to use instead.** Deciding whether a command may run is the agent CLI's
job:

- Move `safe_commands`, `stacks` and `extra` entries into **your agent CLI's own
  allow rules** — its project-level or user-level allowlist. That is the only
  place a standing grant can live, and it is what makes a routine `cargo test`
  stop prompting. `git paw approvals` reports which prompts recur, with a hint
  for which of those two allowlists fits. A claude-family worker reads only the
  project-level and project-local rules: a user-level rule reaches it only with
  `inherit_operator_config = true` on its [`[clis.<name>]` entry](#custom-clis),
  so prefer the project-local allowlist that
  [`git paw setup-cli`](../user-guide/cli-setup.md) writes.
- For a run that must not stop for prompts at all, set
  `[workers] approval = "full-auto"` and run inside the documented
  [sandbox](../user-guide/sandbox.md). Note that `full-auto` skips the prompts
  entirely, so nothing is escalated either.
- `approve_worktree_writes` and the protected-path and `.git/`-write rules it
  interacted with are gone. Those writes now reach a human like any other
  prompt; for mechanical enforcement use deny rules in the CLI's own settings,
  or the sandbox.

See [Agent permissions](../user-guide/supervisor.md#agent-permissions) and the
[Security Posture](../user-guide/security-posture.md).

> **Durable grants the classifier already accepted.** Up to v0.16.0 the
> classifier preferred the "Yes, and don't ask again" option for prompts it
> judged safe, and your agent CLI persisted those as permanent permission rules
> in its own settings file. Retiring the classifier stops new ones being
> created; it removes none. Review that file and delete grants you did not
> intend — git-paw never edits or deletes it.

## opsx role gating

```toml
[opsx]
role_gating = "warn"  # "warn" (default) | "block" | "off"
```

git-paw cannot add a permission check to the `/opsx:verify` and `/opsx:archive`
slash commands themselves (they live in the OpenSpec project). Instead, when the
session's spec engine is OpenSpec, a post-commit guard watches for **archive
activity committed from a coding-agent worktree** and reacts per `role_gating`:

| Mode | Behaviour on a coding-agent archive |
|---|---|
| `warn` (default) | publish an `agent.feedback` to the offending agent **and** record an `agent.learning` with category `permission_pattern` |
| `block` | warn behaviour **plus** publish an `agent.feedback` to the orchestrator requesting it revert the offending commit (the orchestrator performs the revert via its merge-orchestration skill — git-paw never runs `git revert` itself) |
| `off` | guard disabled entirely |

The guard is **inert under non-OpenSpec engines** (`speckit`, `markdown`, or no
spec source) regardless of the mode, and the `/opsx:` forbidden-command sections
are omitted from the bundled coordination/orchestrator skills there too.

A commit is treated as archive activity when **either** its message matches the
canonical archive shape `chore(specs): archive <name>; sync deltas to main
specs` **or** its diff moves files into `openspec/changes/archive/<name>/`
and/or adds a main spec under `openspec/specs/<capability>/spec.md`. The
orchestrator's own archives (agent id `orchestrator`, or the deprecated
`supervisor`) never count as a violation. See the
[Coordinated mode guide](../user-guide/supervisor.md#opsx-role-gating) for how
to read the warning text and tune `block` mode with `[orchestrator] auto_revert`.

> **v0.6.0 behaviour change.** `role_gating` defaults to `warn`. Sessions where a
> coding agent archives a change will now see guard feedback and a learnings
> record. Set `role_gating = "off"` to restore the v0.5.0 (no-guard) behaviour.

## Governance

Point git-paw at your project's existing governance documents so the orchestrator can read them as context. All fields are optional — list only the docs you have.

```toml
[governance]
adr = "docs/adr"                          # directory of ADR files
test_strategy = "docs/test-strategy.md"   # single Markdown file
security = "docs/security-checklist.md"   # single Markdown file
dod = "docs/definition-of-done.md"        # single Markdown file
constitution = ".specify/memory/constitution.md"  # single Markdown file
readme = "README.md"                      # repository README
docs = "docs/src"                         # documentation root directory
```

| Field | Kind | Description |
|-------|------|-------------|
| `adr` | directory | Architecture Decision Records. git-paw does not care which convention (Nygard, MADR, `adr-tools`) — point at the folder where they live. |
| `test_strategy` | file | The team's test-strategy document. |
| `security` | file | Security checklist (OWASP-style, project-specific, whatever the team uses). |
| `dod` | file | Definition of Done for completed work. |
| `constitution` | file | Project constitution. Spec Kit users normally let this auto-wire (see below). |
| `readme` | file | Repository README. Surfaced by the MCP `get_readme` tool ([MCP server](../user-guide/mcp.md)); unset → the tool returns `null`. |
| `docs` | directory | Documentation root. Surfaced by the MCP `list_docs`/`get_doc` tools, which enumerate and read `*.md` files confined to this directory; unset → those tools return empty/`null`. |

git-paw does not dictate the structure, format, or rubric of any of these documents. The orchestrator reads them as context and applies judgment during its existing audit flow. There is no `[governance.gates]` table and no per-doc enforcement switch — gating-per-doc would require git-paw to define "failure" for each doc type, and that is a process choice your team owns.

Paths are stored verbatim and resolved against the repository root at use time. Relative paths point at files inside the repo; absolute paths are accepted as-is. A path that does not exist still loads cleanly — git-paw does not stat the filesystem at config-load. If you point at a missing file, the runtime consumer flags it.

### Spec Kit constitution auto-wiring

When `governance.constitution` is unset AND `[specs] type = "speckit"`, git-paw probes for `<specs_dir>/../memory/constitution.md`, then `<specs_dir>/../.specify/memory/constitution.md`, and, if present, populates `governance.constitution` automatically. This means a typical Spec Kit project (with `specs/` and `.specify/memory/constitution.md`, or the legacy `.specify/specs/`) gets the constitution wired up without any `[governance]` entry.

Explicit values always win. If `governance.constitution` is set to anything — including a path that does not exist or an empty string — auto-wiring is skipped:

```toml
[governance]
constitution = ""   # disables auto-wiring without deleting the slot
```

Auto-wiring only runs for the Spec Kit backend. With `[specs] type = "openspec"`, `type = "markdown"`, or no `[specs]` section, `governance.constitution` stays whatever the TOML says (defaulting to `None`).

### What the orchestrator does with these paths

This `[governance]` table is the storage slot. The runtime consumer is the orchestrator's context, which lists each configured doc so the orchestrator can read it and apply it to its audit. See the [Governance](../user-guide/governance.md) chapter of the user guide for what that looks like end-to-end.

## MCP

```toml
[mcp]
name = "my-project"        # optional; default: "git-paw"
allow_repo_writes = false  # optional; repository config only
```

| Field | Default | Purpose |
|-------|---------|---------|
| `name` | `"git-paw"` | The identity the `git paw mcp` server advertises as `serverInfo.name` in the MCP `initialize` handshake. Set a custom value to distinguish multiple repositories that each run an MCP server. Distinct from the client-side `mcpServers` key (the display label in clients like Claude Desktop), which you rename independently. See the [MCP server](../user-guide/mcp.md) chapter. |
| `allow_repo_writes` | `false` | Whether the MCP server may write file content into this repository. When `true`, a root session (a server in the main working tree) gets the spec-authoring write tools `create_spec` and `write_spec_artifact`. See [Spec authoring](../user-guide/mcp.md#spec-authoring-repository-writes-root-session-only). |

The section is optional; omitting it (or `name`) makes the server advertise `git-paw`.

`allow_repo_writes` is the repository's consent, so it is honoured **only from the repository's own `.git-paw/config.toml`**. A value in the user-level config has no effect. The server reads it once at startup, so restart the MCP server after changing it. It never enables writes from a worktree session. It governs only tools that write file content into the repository: it does **not** gate the root-session lifecycle tools (`start_session`, `pause_session`, `stop_session`, `purge_session`) or the verdict tools (`publish_verified`, `publish_feedback`), which follow the root-session rule alone. The read-only `validate_spec` is available whatever its value.

## Dashboard

Configure the dashboard: an opt-in view of token and cost usage and of the
broker log. When a session has one, it is pane 0, the full-width top row
above the agent grid, in every mode. Without one, the agents start at pane 0
and the agent grid uses the whole window. See
[Dashboard](../user-guide/dashboard.md).

```toml
[dashboard]
enabled = true

[dashboard.broker_log]
max_messages = 500
default_visible = true
height_lines = 20
```

| Field | Default | Description |
|-------|---------|-------------|
| `enabled` | `false` | When `true`, new sessions that run the broker get a dashboard pane. The dashboard needs the broker: with `enabled = true` and no broker, a session gets no dashboard and the launch still succeeds. `git paw start --dashboard` overrides it for one launch (and fails when the launch runs no broker). A session keeps the dashboard it was started with: restart from pause and recovery follow the session record, not this key. A version-1 file can imply `true`; see [Version-1 configs keep their dashboard](#version-1-configs-keep-their-dashboard). |
| `show_message_log` | `false` | Accepted for older configs and has no effect. The **Broker log** panel below replaced the panel it controlled. |

The `[dashboard]` table merges as a whole: a repository `[dashboard]` table
(including one holding only `[dashboard.broker_log]`) replaces the global one,
so a global `enabled = true` does not carry over into it.

### Broker log panel

The `[dashboard.broker_log]` table configures the **Broker log** panel, a
scrolling, type-filterable view of recent broker messages below the usage
panel.

| Field | Default | Description |
|-------|---------|-------------|
| `max_messages` | `500` | Maximum number of messages retained in the panel's in-memory ring buffer. When the buffer is full, the oldest message drops off as new ones arrive. The log is in-memory only and is not persisted across dashboard restarts. |
| `default_visible` | `true` | Whether the panel is shown when the dashboard first launches. The `l` hotkey toggles visibility at runtime regardless of this value. |
| `height_lines` | `20` | Number of terminal rows the panel occupies when visible — raised from the v0.6.0 fixed `12` so more messages show without scrolling. The usage panel keeps a positive minimum height and absorbs slack, so the broker log stays at this height on tall terminals and yields space before the usage panel shrinks on short ones. |

An absent `[dashboard.broker_log]` table — as in any v0.5.0 config —
loads these defaults, so existing config files parse unchanged.

See [Dashboard](../user-guide/dashboard.md) for the panel's hotkeys,
filter chips, and details overlay.

### Multi-repo configuration

Each repository can have its own dashboard settings in `.git-paw/config.toml`. The repo-level config overrides the global config.

## Layout

Configure the visual styling git-paw applies to the tmux sessions it creates, and the shape of the agent grid.

```toml
[layout]
border_affordances = true  # default
max_agents = 25            # default
agents_per_row = 5         # default
```

| Field | Default | Description |
|-------|---------|-------------|
| `max_agents` | `25` | Most coding agents one session may hold. A launch (bare, spec-driven or coordinated) above it is refused before any worktree is created, with an error naming the cap and how to split (`--branches <subset>`) or raise it. `git paw start --max-agents <N>` overrides it for one launch. Must be at least 1; `0` fails config loading. |
| `agents_per_row` | `5` | Most agent panes side by side in one grid row; more agents start a new row. Must be at least 1; `0` fails config loading. Each pane gets about `window width / agents_per_row` columns (less one column per separator), so on a 200-column terminal 5 per row is about 39 columns per pane and 8 per row about 24. |
| `border_affordances` | `true` | When `true`, git-paw applies *pane affordances* to the sessions it creates: double-line pane borders (`═║` instead of the default `─│`), a per-pane label bar showing each pane's index and role/branch (e.g. `0: dashboard`, `1: feat/foo`, `2: feat/bar`), a dim border on inactive panes, and a cyan-bold border on the focused pane. Set to `false` to opt out and inherit your own tmux styling instead. |

The styling options are scoped to git-paw-managed sessions (`paw-*`) only — your other tmux sessions are never touched. They apply to both bare and coordinated sessions.

**This setting is purely visual.** Independently of it, git-paw tags every pane it creates with a pane-scoped `@paw_role` tmux option naming that pane's role (`dashboard`, or the agent's branch). The option draws nothing on its own — only the label bar above renders it — but `git paw status` and `git paw doctor` use it to tell a coding-agent pane from an infrastructure pane when they check whether a session's agents are still running. Turning affordances off therefore changes how a session looks, never how accurately its state is reported.

**Without colour.** With `NO_COLOR` set to a non-empty value when the session launches, the affordances carry text attributes only: the focused pane's border is bold (`pane-active-border-style bold`), the other borders use your terminal's default (`pane-border-style default`), and the label bar is reverse video without a colour. The double border lines and labels are unchanged.

**When to disable.** Turn `border_affordances` off if you run a tmux theme you prefer, are on tmux older than 3.2 (where the double border lines aren't recognised — git-paw warns and continues, but you may prefer the consistent default look), or find the label strip noisy on small terminals.

**The grid is fixed per session.** git-paw records the effective `max_agents` and `agents_per_row` when a session launches. `git paw add` and `git paw remove` re-tile, and check the cap, with those recorded values, and recovery rebuilds the same grid — it never refuses a session because the cap was lowered since. Edit the config and the next launch picks the new values up; a running session keeps its own. A session saved by an earlier git-paw uses the defaults.

**`[layout]` is replaced as a whole.** A repository's `[layout]` table overrides the global one entirely rather than key by key, so a repo config that sets only `agents_per_row` leaves `border_affordances` and `max_agents` at their defaults, not at the global values.

See [Coordinated mode](../user-guide/supervisor.md) for how the labelled layout looks in a coordinated session.

## Finish

Choose how [`git paw finish`](../cli-reference.md#git-paw-finish) integrates a branch whose target has commits the branch does not contain.

```toml
[finish]
strategy = "ff-only"  # default
```

| Field | Default | Description |
|-------|---------|-------------|
| `strategy` | `"ff-only"` | `"ff-only"` integrates only by fast-forward and refuses a diverged branch with exit code 3. `"merge-commit"` fast-forwards when it can and otherwise creates a merge commit whose parents are the target tip and the branch tip; a conflicting merge is still refused with exit code 3. `--ff-only` and `--merge-commit` override this for one invocation. |

A config without `[finish]` loads unchanged and resolves to `"ff-only"`. The table is top-level because `finish` works for every session, coordinated or bare.

## Merging Rules

When both global and repo configs exist, they merge with these rules:

| Field | Merge behavior |
|-------|---------------|
| `default_cli` | Repo wins |
| `default_spec_cli` | Repo wins |
| `branch_prefix` | Repo wins |
| `mouse` | Repo wins |
| `worktree_placement` | Repo wins |
| `docs_base_url` | Repo wins |
| `clis` | Maps merge (repo overrides per-key) |
| `presets` | Maps merge (repo overrides per-key) |
| `specs` | Repo wins |
| `logging` | Repo wins |
| `broker` | Repo wins |
| `default_mode` | Repo wins |
| `orchestrator`, `workers`, `drive` | One unit: if the repo file sets any of the three tables (or a sub-table), the global file's three tables are ignored; otherwise the global ones apply. A version-1 `[supervisor]` table is migrated first, so it counts as setting them. Exception: `[workers] approval` and `[orchestrator] approval` merge per value (repo wins when set, else global), so an unset approval never overrides a set one |
| `dashboard` | Repo wins |
| `governance` | Per-field merge (repo wins on each set field, unset fields fall back to global) |
| `layout` | Repo wins |
| `finish` | Repo wins |
| `opsx` | Repo wins |
| `mcp` | Per-field merge (repo wins on each set field, unset fields fall back to global) |
| `worktree` | Repo wins (the whole table, including its `env`, `ports`, and `hooks` sub-tables) |

**Example:** A global `[workers] approval = "full-auto"` does not reach a
repository whose file sets only `[orchestrator.gates] test_command`: the
repository's coordination tables replace the global ones as a whole, so the
worker approval resolves to its default `"auto"`.

**Example:** If global config defines `[clis.my-agent]` and repo config defines `[clis.my-agent]` with a different command, the repo version wins. But a `[clis.other-tool]` in global config still appears — maps are merged, not replaced.

## Compatibility and versioning

The `config.toml` layout is a contract. These rules govern how it changes:

- **Absent means 1.** A file with no [`version`](#version) key is version 1,
  exactly the layout git-paw accepted before the key existed.
- **Additive keys do not bump the version.** A new optional key with a default
  is added within the current version; an older git-paw ignores it, and
  `git paw doctor` lists it under unknown fields.
- **Only an incompatible change bumps it.** Renaming, moving, or changing the
  meaning of a key raises the version. git-paw then reads every older version
  by migrating it in memory as it loads; any notes the migration prints go to
  stderr. Version 2 moved the `[supervisor]` table — see
  [Migrating from `[supervisor]`](#migrating-from-supervisor).
- **git-paw never rewrites a file to migrate it.** Loading never writes,
  renames, or touches the file on disk. Only commands that already save the
  config (`add-cli`, `remove-cli`) write it, and they write the current
  version.
- **A newer version is refused.** A file declaring a version this git-paw does
  not know fails to load with an error telling you to upgrade git-paw, rather
  than being misread.

### Script-read keys

The bundled helper scripts read these keys straight from `config.toml`, so their
names and places are part of the contract too:

- `[broker] port`
- `[broker] bind`
- `docs_base_url` (top level)
- `[orchestrator.gates] test_command`
- `[drive] no_progress_window_seconds`
- `[drive] context_bloat_threshold_k`
- `[drive] blocked_on_orchestrator_window_seconds`

As migration support, each of the last four falls back to its version-1 key
when the version-2 key is absent — through the TOML parser and through the
regex fallback alike:

- `[supervisor] test_command`
- `[supervisor] no_progress_window_seconds`
- `[supervisor] context_bloat_threshold_k`
- `[supervisor] blocked_on_supervisor_window_seconds`

Renaming or moving any of them requires a schema version bump and an updated
script in the same release.

## Graceful Absence

If no config files exist, git-paw uses defaults:
- No default CLI (prompts for selection)
- Mouse mode enabled
- No custom CLIs
- No presets

## Checking your configuration

`git paw doctor` reports what git-paw actually resolved from the files above —
whether `.git-paw/config.toml` parses, its schema [`version`](#version), the
effective `worktree_placement`, the
resolved spec system and its spec count, the `[broker]` bind/port state, and
and, when coordinated mode is the default, whether each `[orchestrator.gates]`
command's binary is on `PATH` (the **Coordination** group). It also flags
keys this version does not recognise, which is the quickest way to catch a
typo'd field that would otherwise be silently ignored.

Doctor adds **no configuration fields of its own** — it only reads the settings
documented on this page. See the [Doctor chapter](../user-guide/doctor.md).

```bash
git paw doctor          # grouped report
git paw doctor --json   # same checks, machine-readable
```
