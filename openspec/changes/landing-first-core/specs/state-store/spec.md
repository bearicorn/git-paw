## Purpose

Where git-paw keeps what it knows between runs, outside the repository: one folder per clone,
versioned files written atomically and privately, and locks that a killed command never leaves
behind.

## ADDED Requirements

### Requirement: One folder per clone

State SHALL live in `$XDG_STATE_HOME/git-paw/<repo>/` (default `~/.local/state`), where
`<repo>` is the clone's folder name and a hash of its canonical path, so two clones of the same
name never share state; nothing SHALL be written inside the repository's tracked tree. The worktrees of a bare repository SHALL
share one folder, named after the folder around it, which needs a `.git` file that leads to it.

#### Scenario: Two clones named alike

- **GIVEN** two clones both named `app` in different folders
- **WHEN** each runs a command
- **THEN** each has its own state folder

### Requirement: Private, atomic writes

State folders SHALL be created `0700` and files `0600`; every write SHALL go to a temporary file
that is synced and renamed into place; git-paw SHALL refuse to write state through a symbolic
link.

#### Scenario: A symlinked state file

- **GIVEN** a state file replaced by a symbolic link
- **WHEN** git-paw writes it
- **THEN** it refuses, naming the link

### Requirement: Versioned records

Every state file SHALL carry `"version": 1`; a file with a newer version SHALL be refused with
the upgrade to make.

#### Scenario: A record from a newer git-paw

- **GIVEN** a branch record with `"version": 2`
- **WHEN** git-paw reads it
- **THEN** it refuses and says to upgrade git-paw

### Requirement: Locks

Writes SHALL hold a lock on the state folder, and a change to a shared list or to git's exclude file
SHALL hold one from its read to its write; a command SHALL wait up to a minute for its turn at
these. A landing SHALL hold a lock per target, waiting two seconds and then refusing. Locks SHALL be
released when the process ends, even when it is killed.

#### Scenario: Two landings onto one target

- **GIVEN** a `land` onto `main` running
- **WHEN** a second `land` onto `main` starts
- **THEN** after two seconds the second exits 2, naming the process that holds the lock

#### Scenario: Many commands at once

- **WHEN** eight `git paw provision` commands run at the same time
- **THEN** all succeed, and each worktree's record is kept
