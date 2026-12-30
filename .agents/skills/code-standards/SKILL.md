---
name: code-standards
description: git-paw's code patterns and refactor rules — how to structure, decouple, and refactor code so it stays testable and behavior-preserving. Use when implementing a feature, decoupling a module, refactoring, or reviewing a change. Defines the ports, where code goes, the error and idiom rules, and the contracts a refactor must not change.
license: MIT
compatibility: git-paw (Rust, cargo)
---

# Code Standards

Use when **writing**, **decoupling**, **refactoring**, or **reviewing** git-paw code. See the
`test-strategy` skill for the test side and `docs/src/architecture.md` for the design itself.

## Why these standards — non-functional requirements

Every rule here serves a quality attribute. git-paw rewrites branches, moves the base branch and
pushes, often with nobody watching, so its **defining** attributes are **safety of the person's
work**, **reliability when unattended**, and **stable contracts** (config, `--json`, exit codes,
state files). When they conflict: **Safety → Reliability → Contract stability → Internal quality →
DX**. Full set, conflict table and the review test:
[references/non-functional-requirements.md](references/non-functional-requirements.md).

## Non-negotiable rules

- **No `unwrap()`/`expect()` in non-test code**: return a `PawError` with `?`. `just lint` enforces it.
- **Docs**: every public item has `///`; every module has `//!`.
- **Errors** are `PawError::failed` (exit 1: something went wrong) or `PawError::refused` (exit 2:
  nothing was attempted). Every message says what to do next. Once something was attempted, a refusal
  is a failure.
- **Echoed text** (branch names, git's words, a host's output) goes through `Output`, which strips
  control characters. A branch name in a printed command goes through `util::arg`, which quotes it.
- **Behavior-preserving refactors** touch structure only, never the CLI, config, JSON, exit codes or
  state files. A behavior change is not a refactor (see below).

## Where code goes

| The code… | Goes in |
|---|---|
| Decides something from facts it is given | `src/core/`, as a plain function with a table of tests |
| Runs a command's steps, reading and acting through ports | `src/app/`, taking an `Env` and an `Output` |
| Talks to git, files, processes, the clock, the terminal or the store | `src/adapters/`, behind a trait in `src/ports.rs` |
| Defines a command's arguments | `src/args.rs` |
| Parses, dispatches, maps exit codes | `src/cli/` |
| Reads or checks config | `src/config/` |

- Dependencies point inward: `cli → app → core`. `core/` reaches nothing outside; `app/` reaches it
  only through the six ports. `tests/architecture.rs` fails on a break.
- Only `src/cli/wire.rs` builds the real adapters.
- Split a file when it mixes responsibilities, not for its length alone. Move a large inline test
  module to its own file first.

## Patterns to reach for

- **Observe, decide, apply.** Read the facts through the ports, hand them to a `core/` function, then
  act on its answer. The decision never reads anything itself.
- **A port speaks git-paw's language**: "is anyone working here?" (`Activity`), not "run `lsof`".
- **Argument lists, never a shell.** Every command is a `Vec<String>`; placeholders fill inside one
  argument. Put `--` or a full `refs/heads/…` name between git's options and a name from outside.
- **Preset data over branches in code.** What differs per host is a line in `presets/hosts/*.toml`.
- **Records change under a lock**, read to write, through `src/app/records.rs`.

## Rust and CLI practices

The checklists that bind here are in
[references/rust-api-guidelines.md](references/rust-api-guidelines.md) and
[references/cli-and-devtool-design.md](references/cli-and-devtool-design.md). In short:

- stdout carries the result (or one `--json` object); progress, notes and warnings go to stderr.
- Ask only at a terminal; off one, refuse and name the flag or argument to pass.
- Exit codes keep their meaning: `0` done, `1` error, `2` nothing attempted, `3` stopped short,
  `128+signal`.
- No new dependency outside AGENTS.md's approved set.

## Contracts a refactor must not change

- The CLI: commands, flags, exit codes and the removed-command notices.
- The config: keys, their types, defaults and layering.
- `--json`: keys only get added within a `schema_version`, and none is ever left out.
- State files: `"version": 1`; new fields take `#[serde(default)]`, so older records still load.
- The order of journal, rebase, gate and restore in `src/app/land/`: the journal is written before
  anything moves.

## Refactor rules

- **Report before removing.** "Unused" may be public API: check `pub` visibility and `tests/` first.
- **Small, test-gated steps**: `just check` green before and after; no reformatting of untouched code.
- **A bug fix is not a refactor**: it ships with a test that fails without it.

## Review checklist

- [ ] No new `unwrap`/`expect` in non-test code; the right one of `failed` and `refused`.
- [ ] Public items documented.
- [ ] Decisions in `core/`; everything outside goes through a port.
- [ ] No shell, no string built into a command; names from outside can't be read as options.
- [ ] No CLI, config, JSON or state-file change unless the change's spec says so.
- [ ] A behavior change carries a test that fails without it.
- [ ] `just check` and `just deny` green, by real exit code, not piped output.

## Related skills

`definition-of-done` (the whole checklist), `concept-decoupling`, `test-strategy`,
`doc-completeness`, `security-and-safety-review`, `export-agnosticism`.
