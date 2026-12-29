# verification Specification

## Purpose

Named checks that decide whether a branch may land: which ones run, where, with what setup and
time limit, how their results are kept and reused, and how a failure that comes from the base is
told apart from one the branch caused.

## Requirements

### Requirement: Named checks

Checks SHALL be named argument lists under `[verify.checks]`; `[verify] gate` names those `land`
runs on the commit that lands, `quick` those an agent runs before it stops, and a branch type's
`gate` overrides the repository's. An unset gate SHALL mean no gate, and `land` SHALL then land
only a branch that needs no rebase.

#### Scenario: No gate and a rebase

- **GIVEN** no gate configured and a branch behind its target
- **WHEN** `git paw land <branch>` runs
- **THEN** the branch is held, back on its old tip, with the reason `no gate configured`

### Requirement: Every gate check runs

`git paw verify [<branch>...] [--check <name>] [--json]` SHALL run every gate check, even after
one fails, and exit 3 when any fails.

#### Scenario: One failure among two checks

- **GIVEN** a gate of `lint` and `test`, where `test` fails on the branch
- **WHEN** `git paw verify <branch> --json` runs
- **THEN** it exits 3, `test` is `fail` and `lint` is `pass`

### Requirement: Where checks run

Checks SHALL run in the branch's own worktree when it is clean, and otherwise in a scratch worktree
git-paw removes afterwards; `verify` SHALL refuse, exiting 2, when the branch's worktree has
uncommitted changes or untracked files that git doesn't ignore, since the checks would see them and
the commit wouldn't have them, or when a rebase or bisect stopped halfway there. Files git-paw
itself puts in a worktree SHALL be ignored.

#### Scenario: Scratch worktrees are removed

- **WHEN** `verify` checks a branch checked out nowhere
- **THEN** afterwards `git worktree list` shows only the main checkout

#### Scenario: A file nobody added

- **GIVEN** a worktree with a new file git neither tracks nor ignores
- **WHEN** `git paw verify` runs there
- **THEN** it exits 2 naming the file

#### Scenario: A rebase stopped halfway

- **GIVEN** a branch whose worktree has a rebase stopped at a conflict
- **WHEN** `git paw verify <branch>` runs
- **THEN** it refuses, saying that the rebase is under way, and no check runs

### Requirement: Setup and time limits

`[verify] setup` SHALL run before the first check in a worktree and again after a rebase changes
a file in `setup_on`. A check running longer than `[verify] timeout` (default 30 minutes) of
time the machine is awake SHALL be stopped with its whole process group and count as failed. A
check that ended but left a background child holding its output SHALL NOT keep git-paw waiting. After
a signal no further check SHALL start; only a scratch worktree's `on_remove` SHALL still run, for at
most a minute. When
the setup fails, no check SHALL run and the branch SHALL be held with what the setup said.

#### Scenario: A check that hangs

- **GIVEN** `timeout = "1s"` and a check that sleeps for a minute
- **WHEN** it runs
- **THEN** it is stopped after about a second, with its children, and reported as timed out

#### Scenario: A setup that fails

- **GIVEN** a `[verify] setup` that exits 1
- **WHEN** a branch is landed
- **THEN** it is held naming the setup, and no check has run

### Requirement: Results are kept per commit

Each check's result and output SHALL be saved per commit; a pass SHALL be reused only for the same
commit, check argument list and setup argument list. No result SHALL be kept when files changed or
appeared in the worktree, or its `HEAD` moved, while the checks ran.

#### Scenario: Running verify twice

- **WHEN** `verify` runs twice on an unchanged branch
- **THEN** the second run reports each passed check as reused and runs none of them

### Requirement: Base broken

When a check fails on the branch, git-paw SHALL run it on the target's tip too and report the
failure as `base broken` when the target fails it as well.

#### Scenario: The target fails the same check

- **GIVEN** the target's tip already fails `test`
- **WHEN** `git paw verify <branch> --check test --json` runs
- **THEN** it exits 3 and lists `test` under `base_broken`
