# session-runtime-isolation Specification

## Purpose
Make parallel worktree sessions independent at runtime, not just in git. When a
worktree is created, git-paw provisions its runtime state: it copies declared
env files verbatim (never symlinks — a copy diverges cleanly and drift surfaces
at merge), allocates an index-derived, collision-free port block written to a
generated `.env.local`, and runs consumer-authored `on_create`/`on_remove`
lifecycle hooks (with `on_create` stdout merged into that `.env.local`) as the
general escape hatch for stack-specific isolation such as per-worktree
databases. Every mechanism is opt-in `[worktree.*]` config and export-agnostic:
git-paw ships copy / allocate / run-a-hook, never a stack, port list, or driver.

## Requirements

### Requirement: Env-file provisioning copies declared files into each worktree

git-paw SHALL, when creating a worktree, copy each file listed in
`[worktree.env] copy` verbatim from the repository root into the new worktree,
performing the copy after the worktree is created and before the agent process
is launched. The propagated file MUST be an independent copy, not a symlink, so
that edits in one worktree do not affect the source or any sibling worktree.

**Test:** `tests/worktree_env_provisioning.rs`

#### Scenario: Declared env file is copied into a new worktree
- **WHEN** `[worktree.env] copy = [".env"]` is configured, `.env` exists at the repository root, and a worktree is created
- **THEN** a byte-for-byte copy of `.env` exists at the root of the new worktree

#### Scenario: Copied env file is independent of the source
- **WHEN** a worktree's copied `.env` is modified after provisioning
- **THEN** the repository-root `.env` and every sibling worktree's `.env` are unchanged (the copy is not a symlink to shared state)

#### Scenario: Missing declared file is skipped without failing the create
- **WHEN** `[worktree.env] copy` lists a file that does not exist at the repository root
- **THEN** git-paw skips that file, emits a warning, and completes the worktree creation successfully

#### Scenario: Provisioning precedes agent launch
- **WHEN** a worktree with `[worktree.env] copy` configured is created for an agent session
- **THEN** the copied files are present in the worktree before the agent's CLI process starts

### Requirement: Per-worktree port allocation writes a generated `.env.local`

git-paw SHALL assign each worktree a distinct port block derived from its index
in session state, computed as `base + index * stride`, and MUST write one
`VAR=<port>` line per entry of `[worktree.ports] vars` into a generated
`.env.local` in the worktree, assigning ports sequentially within the block
(the Nth listed var receives `base + index * stride + N`). The generated
`.env.local` MUST NOT overwrite a copied `.env`; port values live only in
`.env.local`.

**Test:** `tests/worktree_port_allocation.rs`

#### Scenario: First worktree receives the base port block
- **WHEN** `[worktree.ports] base = 3000, stride = 10, vars = ["PORT", "VITE_PORT"]` and the worktree has session-state index 0
- **THEN** the worktree's generated `.env.local` contains `PORT=3000` and `VITE_PORT=3001`

#### Scenario: Subsequent worktrees receive non-overlapping blocks
- **WHEN** a second worktree has session-state index 1 under the same configuration
- **THEN** its `.env.local` contains `PORT=3010` and `VITE_PORT=3011`, and no port collides with any other active worktree

#### Scenario: Port allocation does not mutate the copied env file
- **WHEN** both `[worktree.env] copy = [".env"]` and `[worktree.ports]` are configured
- **THEN** the copied `.env` is left byte-for-byte identical to the source and the offset ports appear only in `.env.local`

#### Scenario: A removed worktree's port block is freed for reuse
- **WHEN** a worktree is removed or purged
- **THEN** its port block is released, and no two concurrently active worktrees are ever assigned overlapping blocks across add/remove churn

### Requirement: Runtime provisioning is opt-in and backward compatible

git-paw SHALL treat `[worktree.env]` and `[worktree.ports]` as optional, and
when neither is configured MUST create worktrees exactly as in prior versions —
copying no files and generating no `.env.local`. git-paw MUST NOT assume any
default filename, port, or stack; it acts only on explicitly declared
configuration.

**Test:** `tests/worktree_env_provisioning.rs`

#### Scenario: Absent configuration preserves prior behavior
- **WHEN** neither `[worktree.env]` nor `[worktree.ports]` is present in `.git-paw/config.toml` and a worktree is created
- **THEN** no files are copied, no `.env.local` is generated, and the worktree is identical to one created by the previous version

#### Scenario: No implicit defaults
- **WHEN** `[worktree.ports]` is configured with an empty `vars` list
- **THEN** no port lines are written to `.env.local` (git-paw supplies no default port variables)

#### Scenario: Existing configuration loads unchanged
- **WHEN** a `.git-paw/config.toml` written by a prior version (with no `[worktree.env]` or `[worktree.ports]` tables) is loaded
- **THEN** it parses successfully with runtime provisioning disabled

### Requirement: Worktree lifecycle hooks provision and tear down per-worktree resources

git-paw SHALL run the consumer-configured `[worktree.hooks] on_create` command,
if present, after env/port provisioning and before the agent process launches,
executing it with the new worktree as the working directory; and SHALL run
`[worktree.hooks] on_remove`, if present, when a worktree is removed or purged.
In both commands git-paw MUST substitute `{worktree_id}` with the worktree's
stable identifier and `{worktree_path}` with its absolute path before execution.

**Test:** `tests/worktree_lifecycle_hooks.rs`

#### Scenario: on_create runs in the worktree before agent launch
- **WHEN** `[worktree.hooks] on_create` is configured and a worktree is created for an agent session
- **THEN** the command runs with the new worktree as its working directory, after env/port provisioning and before the agent's CLI process starts

#### Scenario: Placeholders are substituted
- **WHEN** an `on_create` or `on_remove` command contains `{worktree_id}` or `{worktree_path}`
- **THEN** git-paw substitutes the worktree's stable id and absolute path, respectively, before executing the command

#### Scenario: on_remove runs at worktree teardown
- **WHEN** `[worktree.hooks] on_remove` is configured and a worktree is removed or purged
- **THEN** the command runs before the worktree directory is deleted

### Requirement: on_create stdout merges into the generated `.env.local`

git-paw SHALL capture the standard output of the `on_create` hook, parse it as
`KEY=value` lines, and merge those pairs into the same git-paw-managed block of
the worktree's `.env.local` that port allocation writes, so a hook that
provisions an isolated resource (e.g. a database) can surface its connection
details to the running agent. Non-`KEY=value` output lines MUST be ignored, and
the merge MUST NOT disturb `.env.local` content outside the managed block.

**Test:** `tests/worktree_lifecycle_hooks.rs`

#### Scenario: Hook output becomes environment in .env.local
- **WHEN** an `on_create` hook prints `DATABASE_URL=postgres://localhost/paw_wt1` to stdout
- **THEN** the worktree's `.env.local` managed block contains `DATABASE_URL=postgres://localhost/paw_wt1`

#### Scenario: Hook output coexists with allocated ports
- **WHEN** both `[worktree.ports]` and an `on_create` hook that prints a `KEY=value` line are configured
- **THEN** the `.env.local` managed block contains both the allocated port lines and the hook's key, and no content outside the managed block is altered

#### Scenario: Non-assignment output is ignored
- **WHEN** an `on_create` hook prints diagnostic lines that are not `KEY=value` pairs
- **THEN** those lines are ignored and do not appear in `.env.local`

### Requirement: Hook failure policy protects worktree integrity

git-paw SHALL treat an `on_create` hook's non-zero exit as a provisioning
failure — reporting the hook's exit status and standard error — while an
`on_remove` hook's non-zero exit MUST NOT block worktree removal but MUST be
surfaced as a warning, so a failed teardown never strands a worktree. git-paw
MUST NOT log the captured `KEY=value` values (they may contain secrets such as a
database password).

**Test:** `tests/worktree_lifecycle_hooks.rs`

#### Scenario: on_create failure is reported
- **WHEN** an `on_create` hook exits non-zero
- **THEN** git-paw reports the failure with the hook's exit status and stderr

#### Scenario: on_remove failure does not block removal
- **WHEN** an `on_remove` hook exits non-zero during `git paw remove` or `purge`
- **THEN** the worktree is still removed and git-paw emits a warning about the failed hook

#### Scenario: Captured secret values are not logged
- **WHEN** an `on_create` hook prints a `KEY=value` line whose value is sensitive (e.g. a connection string with a password)
- **THEN** git-paw writes it to `.env.local` without echoing the value to its own logs or stdout

### Requirement: Lifecycle hooks are opt-in and export-agnostic

git-paw SHALL treat `[worktree.hooks]` as optional and, when absent, MUST run no
hooks — behavior identical to configuring env/port provisioning alone. git-paw
MUST NOT assume any database, driver, or stack; it only executes the exact
commands the consumer declares.

**Test:** `tests/worktree_lifecycle_hooks.rs`

#### Scenario: Absent hooks configuration runs nothing
- **WHEN** no `[worktree.hooks]` table is present and a worktree is created or removed
- **THEN** git-paw runs no hook command and worktree lifecycle behaves exactly as without this feature

#### Scenario: No implied database policy
- **WHEN** `[worktree.hooks]` is configured
- **THEN** git-paw runs only the consumer's declared command and provisions no database or resource on its own

### Requirement: Declared repo-local caches are shared into each worktree by symlink

git-paw SHALL accept an optional `[worktree.shared_deps]` table whose `links` list of repository-relative directories is exactly the set of effective entries. When a worktree is created, after env-file copy and port allocation and before the `on_create` hook, git-paw SHALL make each effective entry that passes the safety rules a symlink in the worktree pointing at the same path in the main working tree. An absent table or empty `links` SHALL leave worktree creation and config loading unchanged.

#### Scenario: Declared cache is linked

- **GIVEN** `[worktree.shared_deps] links = ["cache/pkgs"]`, `cache/pkgs` gitignored and populated in the main working tree
- **WHEN** a worktree is created
- **THEN** `cache/pkgs` in the worktree SHALL be a symlink resolving to the main working tree's `cache/pkgs`
- **AND** it SHALL exist before the `on_create` hook runs

#### Scenario: Missing main-tree cache is created empty

- **GIVEN** a declared, gitignored entry that does not exist in the main working tree
- **WHEN** a worktree is created
- **THEN** the main-tree directory SHALL be created empty and the worktree link SHALL point at it

#### Scenario: Absent table changes nothing

- **GIVEN** no `[worktree.shared_deps]` table
- **WHEN** a worktree is created
- **THEN** no symlink SHALL be created and the worktree SHALL be identical to one created by the previous version
- **AND** a config file without the table SHALL load unchanged

#### Scenario: Only declared links are shared

- **GIVEN** `[worktree.shared_deps] links = ["cache/pkgs"]`
- **WHEN** the effective entries are resolved
- **THEN** they SHALL be exactly `cache/pkgs`
- **AND** with `links = []` they SHALL be empty

### Requirement: Shared-cache entries never reach tracked files or build output

Each effective entry SHALL be skipped with a warning naming the entry and the reason, never failing worktree creation, when it escapes the repository, is not gitignored in the main working tree, holds a tracked file, overlaps a build or install output on git-paw's built-in multi-stack forbidden-output list, or already exists in the worktree. git-paw SHALL never delete or replace an existing file or directory to create a link.

#### Scenario: Build output is refused

- **GIVEN** `links = ["node_modules"]` or `links = ["target/debug"]`
- **WHEN** a worktree is created
- **THEN** no link SHALL be created for that entry and a warning SHALL name it as build or install output

#### Scenario: Forbidden outputs are refused in every stack and every position

- **GIVEN** the forbidden-output list, which names outputs of several stacks (such as `target`, `node_modules`, `.venv`)
- **WHEN** an entry equals a listed output, lies inside one, or contains one in the main working tree
- **THEN** the entry SHALL be refused whatever the project's stack

#### Scenario: Entry not ignored by git is refused

- **GIVEN** `links = ["cache"]` where no ignore rule of the main working tree matches `cache/`
- **WHEN** a worktree is created
- **THEN** no link SHALL be created and a warning SHALL name the entry and say it is not ignored

#### Scenario: Tracked content is refused

- **GIVEN** `links = ["vendor"]` where `vendor/` contains tracked files
- **WHEN** a worktree is created
- **THEN** no link SHALL be created and the tracked `vendor/` checkout SHALL be unchanged

#### Scenario: Escaping path is refused

- **GIVEN** `links = ["../shared"]` or an absolute path
- **WHEN** a worktree is created
- **THEN** no link SHALL be created and a warning SHALL be printed

#### Scenario: Existing path is never replaced

- **GIVEN** a declared entry that an earlier step already created as a directory in the worktree
- **WHEN** the shared-cache step runs
- **THEN** the directory SHALL be left untouched and the entry skipped with a warning

### Requirement: Worktree teardown never deletes a shared cache

When a worktree is torn down (`git paw remove`, `git paw purge`, or any command reusing the shared per-worktree teardown), git-paw SHALL remove every shared-cache symlink in that worktree that points into the main working tree before running the `on_remove` hook and before removing the worktree directory. The shared cache's contents in the main working tree SHALL be unchanged by the teardown.

#### Scenario: Removing a worktree keeps the cache

- **GIVEN** a worktree with a shared-cache link to the main tree's `cache/pkgs` holding 10 files
- **WHEN** the user runs `git paw remove <branch>` (or `git paw purge --force`)
- **THEN** the worktree SHALL be removed
- **AND** the main tree's `cache/pkgs` SHALL still hold the same 10 files

### Requirement: Shared caches are declared explicitly and export-agnostic

git-paw SHALL share only the caches the operator lists in `links`. It SHALL NOT derive shared-cache entries from any stack or preset, SHALL NOT enable any entry by default, and SHALL NOT treat its own toolchain as a default. The generated default config SHALL show `[worktree.shared_deps]` only as commented examples for more than one stack.

#### Scenario: Default config has no active shared-cache entry

- **WHEN** `git paw init` generates the default config
- **THEN** any `[worktree.shared_deps]` lines SHALL be commented out and SHALL show examples for more than one stack

#### Scenario: No links, no entries

- **GIVEN** a `[worktree.shared_deps]` table with no `links`
- **WHEN** a worktree is created
- **THEN** no shared-cache link SHALL be created

### Requirement: A coordinated launch's broker answers before on_create runs

In a coordinated launch with the broker enabled, git-paw SHALL start the broker host and wait for it to answer before running any worktree's `on_create` hook, and SHALL register each agent with it as that agent attaches. When provisioning fails, the launch SHALL still tear down the session and its broker host.

#### Scenario: The broker answers while a slow hook runs

- **GIVEN** a coordinated launch of two worktrees whose `on_create` sleeps for 20 seconds
- **WHEN** a client calls the broker's status endpoint 5 seconds after the launch starts
- **THEN** the broker SHALL answer

#### Scenario: A failing hook takes the broker down with the session

- **GIVEN** a coordinated launch whose second worktree's `on_create` exits non-zero
- **WHEN** the launch fails
- **THEN** no broker host for that session SHALL remain running
