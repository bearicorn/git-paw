# diagnostics Specification

## Purpose

Checking that git-paw can work in this repository, and repairing what is git-paw's own to repair,
including everything v0.23.0 left behind.

## Requirements

### Requirement: Doctor checks

`git paw doctor [--json]` SHALL check the git version, each config layer and its findings, that
every configured command's program is found, the host login in host mode, that the worktree folder
is ignored, the local file and records a moved clone left, recorded worktrees against git and the
disk, what a killed `land` left, and landings in each of the last four weeks per project, where one
`land` that landed, opened or updated something counts once; it SHALL exit 1 when any check is an
error and 0 otherwise.

#### Scenario: A missing program

- **GIVEN** a gate check whose program isn't on `PATH`
- **WHEN** `git paw doctor` runs
- **THEN** it exits 1 and names the program

#### Scenario: What a host's `state` prints

- **GIVEN** host mode with a `[land] state` command that asks the host for only `state`, `id` and `head`, and a login check that fails
- **WHEN** `git paw doctor` runs
- **THEN** it warns that `state` prints no `review`, `author`, `fork` or `target`, with what each loss means, and warns about the login

#### Scenario: A clone that moved

- **GIVEN** records for a clone of the same folder name whose path is gone
- **WHEN** `git paw doctor` runs
- **THEN** it names them and the steps to keep them, `git worktree repair` among them

### Requirement: Fixing git-paw's own

`git paw doctor --fix` SHALL remove scratch worktrees whose command ended, put back branches a
killed `land` left rebased, and ignore the worktree folder; it SHALL leave a running `land` alone
and change nothing else. A provisioned worktree that is gone SHALL keep its record, with a warning
naming `git paw clean`, which runs its `on_remove`.

#### Scenario: A worktree deleted by hand

- **GIVEN** a provisioned worktree whose folder was deleted
- **WHEN** `doctor --fix` and then `clean` run
- **THEN** the first warns about it, naming `git paw clean`, and after the second `doctor` reports no warnings

### Requirement: v0.23.0 leftovers

`doctor` SHALL find v0.23.0's session records, their tmux sessions, its managed hook blocks, marker
files, helper files under `.git-paw/`, `AGENTS.md` sections, `.gitignore` lines, its user-level
config (which `init` keeps aside) and the rules `setup-cli` wrote; `--fix` SHALL save each recorded
worktree in `v023-sessions.json` with its CLI and session id, record those still there as git-paw's
own with their port slots, remove the records, strip git-paw's blocks from hooks (deleting a hook
left empty), remove its marker and helper files, print each session id it saved, and name the `tmux
kill-session` command for each session and each rule left in a CLI's settings. Files git tracks
SHALL change only once the base branch has a version 3 config, whatever the local file is, with the commit to make printed.
Files the person added, logs, the session summary and learnings, and `.gitignore` lines that still
hide one of them SHALL stay, and so SHALL everything a symbolic link in `.git-paw/` leads to outside
the repository. While v0.23.0's hooks are in place, `land` SHALL say so, naming `doctor
--fix`.

#### Scenario: A v0.23.0 repository

- **GIVEN** a session record for this repository, a `pre-push` hook that is only git-paw's block, and a `post-commit` hook with the person's own line too
- **WHEN** `git paw doctor --fix` runs
- **THEN** `pre-push` is gone, `post-commit` keeps only the person's line, the record is gone, and `v023-sessions.json` lists its worktrees with branch and CLI

#### Scenario: A linked folder

- **GIVEN** a branch that commits `.git-paw` as a symbolic link to a folder elsewhere, which holds `scripts/sweep.sh`
- **WHEN** `git paw doctor --fix` runs
- **THEN** that file is still there

#### Scenario: While the team still runs v0.23.0

- **GIVEN** a version 2 config on the base branch, helper scripts, and an `AGENTS.md` with git-paw's section
- **WHEN** `git paw doctor --fix` runs
- **THEN** the scripts are gone, `git status` shows no tracked file changed, and `AGENTS.md` is listed as waiting for the version 3 config
