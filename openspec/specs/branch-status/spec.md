# branch-status Specification

## Purpose

Showing where each branch stands and the one command that moves it on, so the person or an
agent driving git-paw never has to work it out from git and the host by hand.

## Requirements

### Requirement: Status

`git paw status [<branch>] [--json]` SHALL list the branches git-paw follows or could land, held
ones first, each with commits ahead and behind, its worktree, its last gate, its hold, its request
and the next command to run, which SHALL be what `land` would do with it; a held one SHALL list the branches waiting on it, and one with commits
since it landed SHALL NOT show as landed. With a branch named, it SHALL also show the hold's steps,
the prompt for the branch's agent, and each check's last result with its saved output, and say when
the kept commit's ref was moved by something else. A request that can't be read SHALL be said on the
branch's line and in `request_error`. A branch whose target doesn't exist SHALL give the command that
makes it. A branch git-paw doesn't know SHALL be refused, exiting 2.

#### Scenario: A branch ready to land

- **GIVEN** `feat/x` one commit ahead of `main`
- **WHEN** `git paw status --json` runs
- **THEN** its row has `ahead` 1 and `next` `git paw land feat/x`

#### Scenario: A held branch

- **GIVEN** a branch held by a failed gate
- **WHEN** `git paw status` runs
- **THEN** its row comes first, marked `HELD`, with the hold's reason and the branches built on it

#### Scenario: One held branch in full

- **GIVEN** a branch held by a failed gate
- **WHEN** `git paw status <branch>` runs
- **THEN** it names each check with its result, the kept commit's ref, and the steps to land the branch

#### Scenario: A request that needs something

- **GIVEN** host mode and a branch whose request has a failing check `lint`
- **WHEN** `git paw status` runs
- **THEN** its next step is to fix the failing check, naming `lint`

#### Scenario: A target that doesn't exist

- **GIVEN** a branch whose type lands on `release`, which doesn't exist
- **WHEN** `git paw status --json` runs
- **THEN** `landed` is false and `next` names `git branch release main`

#### Scenario: Commits the request doesn't have yet

- **GIVEN** an open request and a new local commit
- **WHEN** `git paw status <branch>` runs
- **THEN** its next step is `git paw land <branch>`, which pushes its new commits

#### Scenario: A host that fails

- **GIVEN** a `[land] state` command that fails
- **WHEN** `git paw status --json` runs
- **THEN** the branch's row has the reason in `request_error`, and `landed` is false

#### Scenario: A worktree that is gone

- **GIVEN** a branch whose worktree folder was deleted
- **WHEN** `git paw status` runs
- **THEN** it still lists every branch

### Requirement: Bare git paw

`git paw` with no command SHALL print a short status, the commands to try next and `git paw help
agents`; when v0.23.0 left a config or leftovers it SHALL lead with them, naming `git paw doctor
--fix` and where to read why git-paw changed. A version 3 config with an error SHALL be named with
its error, not taken for v0.23.0's.

#### Scenario: After v0.23.0

- **GIVEN** a version 2 config and a v0.23.0 tmux session record
- **WHEN** `git paw` runs
- **THEN** it names `git paw doctor --fix`, the `tmux kill-session` command for the session, and the README's section on why git-paw changed

#### Scenario: A broken version 3 config

- **GIVEN** a repository file that isn't valid TOML
- **WHEN** `git paw` runs
- **THEN** it names the file and doesn't mention v0.23.0
