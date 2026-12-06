# Contributing to git-paw

Thanks for your interest in contributing! This guide will help you get started.

## Prerequisites

- **Rust** (stable; MSRV 1.96, per `rust-version` in `Cargo.toml`) — install via [rustup](https://rustup.rs/)
- **tmux** — `brew install tmux` (macOS) or `apt install tmux` (Linux)
- **just** — `cargo install just` ([casey/just](https://github.com/casey/just))

## Getting Started

```bash
# Clone the repo
git clone https://github.com/bearicorn/git-paw.git
cd git-paw

# Build
cargo build

# Run all checks (lint + test)
just check
```

## Development Commands

| Command | Description |
|---------|-------------|
| `just check` | Run lint + tests |
| `just test` | Run all tests (tmux tests included — tmux is a hard dependency) |
| `just verify` | Lint + `cargo deny` + the full suite with `--no-fail-fast` + `cargo audit` |
| `just lint` | Run `cargo fmt --check` + `cargo clippy --all-targets -- -D warnings` |
| `just deny` | Run `cargo deny check` (licenses, advisories, duplicate deps) |
| `just audit` | Run `cargo audit` |
| `just coverage` | Generate HTML coverage report |
| `just build` | Build release binary |
| `just install` | Install from local source |
| `just docs` | Build and open mdBook docs |
| `just api-docs` | Build and open Rustdoc |

## Making Changes

### Branch Naming

Use prefixes that match the type of change:

- `feat/` — new feature (e.g., `feat/preset-import`)
- `fix/` — bug fix (e.g., `fix/worktree-cleanup`)
- `docs/` — documentation (e.g., `docs/config-examples`)
- `refactor/` — code restructuring (e.g., `refactor/session-state`)
- `test/` — test additions (e.g., `test/tmux-builder`)
- `ci/` — CI/CD changes (e.g., `ci/coverage-threshold`)

### Commit Messages

We use [Conventional Commits](https://www.conventionalcommits.org/):

```
<type>(<scope>): <description>

[optional body]
```

**Types:** `feat`, `fix`, `docs`, `style`, `refactor`, `test`, `ci`, `chore`, `perf`

**Examples:**

```
feat(detect): add support for custom CLI detection
fix(tmux): handle pane split failure on small terminals
docs(readme): add per-branch CLI example
test(session): add recovery round-trip test
```

### Code Style

- Run `just lint` before committing
- Clippy is configured with `pedantic` warnings — address them
- No `unwrap()` or `expect()` in non-test code — propagate errors with `?`
- Every public item needs a `///` doc comment
- Every module needs a `//!` module doc comment

The no-panic rule is lint-enforced, not just convention. `src/lib.rs` and `src/main.rs`
carry `#![warn(clippy::unwrap_used, clippy::expect_used)]`, so `just lint`
(`cargo clippy --all-targets -- -D warnings`) fails on any new `unwrap()` or
`expect()` in library or binary code. The repo-root `clippy.toml` sets
`allow-unwrap-in-tests` and `allow-expect-in-tests`, so `#[test]` functions and
`#[cfg(test)]` modules stay exempt; integration-test crates under `tests/` are
outside the rule entirely (a panic there is a test failure, which is what you want).

Two limits are worth knowing. Platform-gated code is linted only on a host where that
`cfg` is active, and CI lints on Linux, so a violation inside a `#[cfg(target_os = "macos")]`
block is on you to catch. And an `#[allow(clippy::expect_used)]` silences the lint by
definition — the suppression set is pinned by
`tests/production_panic_free.rs::static_regex_helper_is_the_only_panic_lint_suppression`
instead, so adding one fails `cargo test`.

The one exception is `src/static_regex.rs`. Every regex whose pattern is fixed at
build time is compiled through its `static_regex(pattern: &'static str)` helper,
which holds the sole `#[allow(clippy::expect_used)]` in non-test code; each pattern
passed to it is compiled by a unit test, so a bad pattern fails `cargo test` instead
of panicking in a shipped binary. A pattern that comes from configuration or other
runtime input does not go through the helper — compile it and propagate the error.

### Where agent-facing text lives

Instructions, rules, directives, framing text and task-prompt scaffolding that an agent reads —
in its boot prompt, sidecar, or skill content — belong in a bundled asset under `assets/`
(`include_str!`'d at compile time), never assembled from a Rust `push_str!`/`format!` call.
Compiled code keeps the *assembly*: placeholder substitution, conditional inclusion, per-backend
selection, dedupe, and region gating. Assets are what the no-language-leak audit
(`tests/lang_agnostic_skill_audit.rs`) can see; prose compiled into a `&str` literal is invisible
to it, which is exactly how a git-paw-specific assumption once leaked into every consumer's
session. See the `export-agnosticism` dev skill for the full export-surface inventory.

### Testing Conventions

Every integration test in `tests/` that spawns `tmux` — directly via
`std::process::Command::new("tmux")` or indirectly through a `git paw`
subcommand (e.g. `git paw start`) — MUST apply
`helpers::tmux_test_env()` to its `Command` builder, or
`apply_to_process()` for tests that exercise in-process library code.
The helper points the child process at a per-test tmux socket
directory (`TMUX_TMPDIR`) so a test-induced server crash cannot kill
the user's live `paw-git-paw` supervisor session.

Underneath that per-command rule, `.cargo/config.toml` runs every test
and bench binary through `scripts/test-runner.sh`. The runner removes
`TMUX`, `TMUX_PANE` and `GIT_PAW_BROKER_URL`, points `TMUX_TMPDIR` at a
new private directory under `/tmp`, and kills that directory's tmux
server and removes it when the binary exits or is interrupted. So a
plain `cargo test --no-fail-fast` is safe inside a live git-paw session
and in a worker pane, with no variable to set: no test can reach the
server named in `TMUX` or your default socket, including the in-crate
unit tests that cannot use `tests/helpers`. Socket paths stay short
whatever `TMPDIR` you have. `cargo run` binaries are not affected.
`cargo nextest run`, which `just test` and CI use, goes through the same
runner, once per test; see the contributing page of the docs for its
one-test-at-a-time groups.

`helpers::setup_test_repo()`, `helpers::tmux_test_env()` and the
in-crate tmux test helpers check that the process was isolated, and
panic before starting tmux if it was not. To run a test binary by hand,
outside `cargo test`:

```bash
env -u TMUX -u TMUX_PANE TMUX_TMPDIR="$(mktemp -d /tmp/git-paw-tmux-XXXXXX)" <binary>
```

The runner does not replace `tmux_test_env`: apply it to every
tmux-spawning `Command` so each test gets its own server.

Tests that invoke `git paw` subcommands against the binary (via the
test-helper `cmd()` function) MUST also chain
`.env("HOME", fake_home.path()).env_remove("XDG_DATA_HOME")` so the
subprocess reads/writes its sessions directory inside a `TempDir`
instead of the user's real `~/Library/Application Support/git-paw/`
(macOS) or `~/.local/share/git-paw/` (Linux). The `cmd_iso` helper
in `tests/e2e_tests.rs` bundles both overrides into one call site.

See `openspec/specs/core-ci-hygiene/spec.md` for the requirements, and
`tests/home_xdg_override_conventions.rs` for the standing test that
enforces this pattern across every file in `tests/`.

A fixture that starts a stand-in process in a pane (such as `sleep 3600`)
MUST call `helpers::wait_for_pane_command` before the first liveness read:
until the pane's shell execs the stand-in, liveness reads report the agents
as exited. Long-lived `git-paw` children a test spawns directly (`__broker`,
`start --unattended`, `mcp`) go through `helpers::spawn_paw_child`, so a run
killed before `Drop` has its processes reaped by the next run.

### Known flaky tests

`tests/known_flakes.toml` lists tests known to fail intermittently under
load. Each entry names the test as `<file>::<fn>`, with the observed
`symptom` and the date it was `first_seen`. `tests/flake_register.rs` fails
when an entry names a test that no longer exists.

When a registered test fails, check the failure against its `symptom`. If it
matches, re-run it alone to confirm, and do not spend the change on it. If it
fails some other way, treat it as a real failure. Do not add automatic
retries: a retry hides the flake the register keeps visible.

A test leaves the register only when both hold:

1. Every wait in it polls the condition it asserts. No fixed sleep stands in
   for that condition.
2. It has passed ten consecutive runs of its test binary while the rest of
   the suite runs in parallel.

The commit that removes the entry records those ten runs. Review keeps an
entry whose test still sleeps a fixed time before reading a pane.

### MSRV

The `msrv` CI job runs `cargo +1.96 check --all-targets --locked` on the
toolchain named by `rust-version` in `Cargo.toml`. Raise the two together:
`tests/ci_workflow_conventions.rs` fails when they differ.

### CI jobs

CI runs the test suite once per platform:

| Job | Runner | Runs |
|---|---|---|
| `Coverage (Linux)` | `ubuntu-latest` | The whole suite under `cargo llvm-cov`, headless (`TERM=dumb`, `TMUX` unset), and fails below 80% line coverage. It is the only Linux test run, so it also catches the cold-start regressions `just smoke` looks for. |
| `Test (macos-15)` | `macos-15`, the runner cargo-dist builds the macOS release on | `cargo test --workspace`. |
| `Lint`, `MSRV`, `Security Audit` | `ubuntu-latest` | `cargo fmt --check` and clippy; `cargo check` on the MSRV; `cargo audit` and `cargo deny`. None of them runs the tests. |

`tests/ci_workflow_conventions.rs` fails when a second Linux job runs the
suite, or when the coverage job loses its headless settings.

### Cleaning up stale session files from a past regression

If this convention regressed on your machine before the standing test
existed, your real sessions directory may hold stale JSON files from
test runs — named after a test's temp-project pattern rather than a
project you actually started. The offending test files (fixed across
this rollout) use these `unique_project_name`/`unique_session_name`
prefixes:

- `paw-default-branch-fallback-*`, `paw-rebase-default-*`,
  `paw-rebase-no-rebase-*` — the two originally-regressed files
  (`tests/default_branch_fallback_integration.rs`,
  `tests/rebase_integration.rs`).
- `paw-launch-parity-*` — `tests/start_spec_launch_parity_integration.rs`.
- `paw-approval-*` — `tests/e2e_supervisor_approval_flags.rs`.
- `paw-repo*` — any test built on the shared `setup_test_repo()` helper
  (most of the remaining fixed files) without renaming its tempdir repo;
  these don't accumulate distinctly-named litter the way the
  `unique_project_name` patterns do (every run reuses the same
  `paw-repo`/`paw-repo-N` names), but a stray file may still exist.

These are safe to delete, but **never delete the whole directory** —
it also holds your live session's receipt
(`~/Library/Application Support/git-paw/sessions/paw-<project>.json`
on macOS, `~/.local/share/git-paw/sessions/paw-<project>.json` on
Linux). None of the patterns above can match a real project unless you
happen to have a repo literally named one of those strings — use a
glob that targets the known offending name patterns instead of a
wildcard, and verify your live session's file is not matched before
removing anything:

```bash
cd ~/Library/Application\ Support/git-paw/sessions/   # or ~/.local/share/git-paw/sessions/ on Linux
ls paw-default-branch-fallback-* paw-rebase-default-* paw-rebase-no-rebase-* \
   paw-launch-parity-* paw-approval-* paw-repo* 2>/dev/null
# confirm the listing above does NOT include your live session's file, then:
rm -f paw-default-branch-fallback-* paw-rebase-default-* paw-rebase-no-rebase-* \
      paw-launch-parity-* paw-approval-* paw-repo*
```

This list isn't exhaustive — if you suspect other litter, list the
directory and visually confirm each candidate file is a test artifact
(check its `repo_path` field) before deleting, rather than guessing
from the name alone.

This cleanup only removes litter that already accumulated; it does
not undo any mutation an earlier offending test run may have made to
your actual live session's receipt before this fix landed. There is
no way to recover that retroactively.

## Cold-start smoke before pushing

When your branch touches **tmux, broker, or worktree** code, run
`just smoke-all` before pushing. Local `cargo test` and `just check`
inherit your live `paw-git-paw` dogfood session, which masks
cold-start regressions (e.g. the v0.5.0 `Tmux error: size missing`
bug that took three CI iterations to surface).

```bash
# 1. Pause or kill the dogfood session so tests run cold.
git paw pause                              # if you want to resume later
# or
tmux kill-session -t paw-git-paw           # hard reset

# 2. Run the full smoke matrix.
just smoke-all
```

What each recipe does:

| Recipe | Runs |
|---|---|
| `just smoke` | Host integration tests with `TMUX=""`. Refuses to start if any `paw-*` tmux session is live. |
| `just smoke-container` | Same tests inside an `ubuntu:24.04` container that matches the Linux runner of the `Coverage (Linux)` CI job. macOS dev boxes only. Requires `podman` or `docker`. |
| `just smoke-all` | `smoke` on Linux; `smoke` + `smoke-container` on macOS. |

The first `just smoke-container` run builds the `git-paw-ci` image
(~3–5 min). Subsequent runs are ~10 s startup + ~30 s tests because
the cargo cache and target volume persist between runs. Prune the
caches with `podman volume rm paw-cargo-cache paw-target-cache` when
they grow stale.

## Pull Request Process

1. Fork the repo and create your branch from `main`
2. Make your changes with tests
3. Ensure `just check` passes
4. Write a clear PR description explaining the "why"
5. Link related issues (e.g., "Closes #14")

### PR Checklist

- [ ] `cargo build` compiles without warnings
- [ ] `cargo clippy --all-targets -- -D warnings` passes
- [ ] `cargo fmt --check` passes
- [ ] Tests added/updated for changes
- [ ] Commit messages follow Conventional Commits

## Adding a Custom CLI to the Default List

To add a new AI CLI to the auto-detection list:

1. Add the binary name to `KNOWN_CLIS` in `src/detect.rs`
2. Add the binary to the `## Supported CLIs` line in `README.md` and a row to the table in `docs/src/supported-clis.md`
3. Add a test case in the detection tests
4. Submit a PR with a link to the CLI's homepage

## Questions?

Open an [issue](https://github.com/bearicorn/git-paw/issues) or start a [discussion](https://github.com/bearicorn/git-paw/discussions).
