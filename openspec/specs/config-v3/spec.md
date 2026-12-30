# config-v3 Specification

## Purpose

The version 3 config file that drives git-paw: its sections, the three layers it is read from,
how commands in it are written, and the `config check` and `init` commands that check and write it.

## Requirements

### Requirement: Three layers with provenance

git-paw SHALL read the user file (under `XDG_CONFIG_HOME`), the repository's `.git-paw/config.toml`
as committed on the base branch, and the clone's local file (`~/.config/git-paw/repos/<repo>.toml`),
later layers overriding earlier ones field by field, and SHALL say which layer each value came from.
A file of any layer that is there and can't be read SHALL stop every command that needs the config,
naming the file, since the settings in it would be missed.

#### Scenario: The local file overrides the repository's file

- **GIVEN** the repository's file sets `[land] mode = "local"` and the local file sets `mode = "host"`
- **WHEN** a command reads the config
- **THEN** the mode is `host`, and `config check --json` names the local file as its source

#### Scenario: The repository's file is read from the base branch

- **GIVEN** the committed file differs from the copy in the working tree
- **WHEN** `git paw land --dry-run` runs
- **THEN** it uses the committed file and notes on stderr that the working-tree file is not committed

#### Scenario: A user file that can't be read

- **GIVEN** a user file git-paw has no way to read
- **WHEN** a command that needs the config runs
- **THEN** it stops with an error naming the file, and `doctor` says that the configured commands weren't checked

#### Scenario: The repository's file can't be read

- **GIVEN** a clone without the files' contents, whose remote can't be reached
- **WHEN** a command that needs the config runs
- **THEN** it exits 1 with an error naming the file on the base branch, such as `main:.git-paw/config.toml`

### Requirement: An uncommitted repository file blocks a real landing

A real `land` SHALL refuse, exiting 2, while the repository's config file in the working tree
differs from the committed one or is ignored by git. It SHALL name `git paw init --local` for a file
never committed, and undoing the edit for one that was.

#### Scenario: Edited, uncommitted config

- **WHEN** the person edits `.git-paw/config.toml` without committing and runs `git paw land feat/x`
- **THEN** git-paw exits 2 and says to commit it or undo the edit; `land --dry-run` goes on with a note

### Requirement: Versions

A file with no `version` or `version = 2` SHALL be refused, exiting 2, with the steps to move (`git
paw doctor`, `git paw doctor --fix`, `git paw init`, the commit, and `git paw doctor --fix` once
more); a newer version SHALL be refused with the upgrade to make. A version 2 base file SHALL be
skipped, with a note once a day, when the local file is version 3.

#### Scenario: A version 2 file

- **GIVEN** a committed v0.23.0 config
- **WHEN** any command that needs the config runs
- **THEN** it exits 2 and its message names `git paw doctor --fix` and `git paw init`

#### Scenario: A version 2 base under a version 3 local file

- **GIVEN** a version 2 repository file and a version 3 local file
- **WHEN** two commands run on the same day
- **THEN** the first notes that the version 2 file was skipped, and the second says nothing about it

### Requirement: Commands are argument lists

Every command in the config SHALL be an argument list, run without a shell; placeholders
(`{branch}`, `{target}`, `{base}`, `{name}`, `{worktree}`, `{id}`, `{purpose}`) SHALL expand
inside single arguments; a program path containing `/` SHALL be resolved from the main checkout. The
variables git sets to name a repository (`GIT_DIR` and its like) SHALL NOT reach git or a command
git-paw runs.

#### Scenario: A one-string command

- **WHEN** `config check` reads `lint = "just lint"`
- **THEN** it reports the error and suggests `["sh", "-c", "just lint"]`

#### Scenario: Run from a git hook of another repository

- **GIVEN** `GIT_DIR` set to another repository
- **WHEN** `git paw land feat/here` runs in this one
- **THEN** `feat/here` lands in this repository

### Requirement: Later-release sections

git-paw SHALL accept the sections meant for later releases (`[agents]`, `[roles]`, `[tasks]`,
`[review]`, `[limits]`, `[notify]`, `[display]`, `[mcp]`) and report each as read from that release.
Unknown keys SHALL be reported with the closest known key, also in a section v0.23.0 had too, and a
key of v0.23.0 with what became of it.

#### Scenario: A typo and a v0.25.0 section

- **WHEN** `config check` reads `[land] mdoe = "host"` and an `[agents]` table
- **THEN** it suggests `land.mode` and notes that `[agents]` is read from v0.25.0

#### Scenario: A key of v0.23.0

- **WHEN** `config check` reads `[worktree.shared_deps]` in a version 3 file
- **THEN** it warns that this release ignores the key, and names `[worktree] shared`

### Requirement: Config check

`git paw config check [--strict] [--file <path>] [--json]` SHALL report each finding with its
layer, reading the repository's file from the worktree it runs in, and exit 1 on an error, or on a warning with `--strict`, and 0 otherwise.

#### Scenario: Strict mode fails on a warning

- **GIVEN** a file whose only finding is a warning
- **WHEN** `config check` and `config check --strict` run
- **THEN** the first exits 0 and the second exits 1

### Requirement: Init

`git paw init` SHALL write a commented version 3 file, to the repository (with the worktree folder
added to `.gitignore`) or with `--local` to this clone's local file (with the folder in
`.git/info/exclude`), print the `AGENTS.md` line and the commit to make, and keep a version 2 file
as `config.v2.toml` with a list of what became of each key it sets. v0.23.0's user-level files SHALL
be kept aside the same way. `init --local` SHALL move a repository file nobody committed to the
local file, and only copy the edits of one that was. `init` SHALL refuse, exiting 2, when nothing is to be moved and the file
is already version 3, when the file is from a newer release, when it isn't valid TOML, and when
`.git-paw`, or the config in it, is a symbolic link out of the repository; a file it refuses SHALL stay where it is.

#### Scenario: Moving from version 2

- **GIVEN** a version 2 repository file with a `[finish]` section
- **WHEN** `git paw init` runs off a terminal
- **THEN** the old file is kept as `.git-paw/config.v2.toml`, the list says what became of `finish`, the new file passes `config check --strict`, and `.gitignore` ignores `/.git-paw/worktrees/`

#### Scenario: Already version 3

- **WHEN** `git paw init` runs again
- **THEN** it exits 2 saying the file is already version 3

#### Scenario: A user-level file from v0.23.0

- **GIVEN** a version 3 repository file and a version 2 user file, which every command refuses
- **WHEN** `git paw init` runs
- **THEN** the user file is kept as `config.v2.toml` beside it with the list of its keys, the repository's file is unchanged, and commands work again

#### Scenario: A file from a newer release

- **GIVEN** a repository file with `version = 4`
- **WHEN** `git paw init` runs
- **THEN** it refuses, saying to upgrade git-paw, and moves nothing
