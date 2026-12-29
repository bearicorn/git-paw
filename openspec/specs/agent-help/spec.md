# agent-help Specification

## Purpose

What an agent session, or the harness running it, needs to work with git-paw: one help page,
machine-readable output it can rely on, and clear answers when it reaches for a v0.23.0 command.

## Requirements

### Requirement: Help for agents

`git paw help agents` SHALL print a page for agent sessions: what to do when git-paw lands their
branch, the commands to drive it with `--json`, the exit codes and the JSON contract. It SHALL say how to
work so that a branch lands without a question, and SHALL need nothing only one agent or harness has.

#### Scenario: Reading the page

- **WHEN** `git paw help agents` runs
- **THEN** it exits 0 and the page includes the exit codes

### Requirement: Machine output

Every command's `--json` SHALL print one object on stdout with `"schema_version": 1` first,
every key present (a missing value is `null`); progress and warnings SHALL go to stderr.

#### Scenario: A dry run as JSON

- **WHEN** `git paw land --dry-run --json` runs
- **THEN** stdout parses as one JSON object with `schema_version` 1

### Requirement: Removed commands

Every v0.23.0 command and flag this release removes SHALL print one line naming what replaces it
and exit 2.

#### Scenario: v0.23.0 commands

- **WHEN** `git paw start`, `git paw finish`, `git paw purge`, `git paw config migrate` or `git paw doctor --live` runs
- **THEN** each exits 2 naming its replacement: the harness and `help agents`, `land`, `clean --all`, the steps with `doctor --fix` and `init`, and `doctor`

### Requirement: Shell completions

`git paw completions <shell>` SHALL print a completion script for bash, zsh, fish, elvish or
PowerShell.

#### Scenario: zsh

- **WHEN** `git paw completions zsh` runs
- **THEN** it exits 0 and prints a script for `git-paw`
