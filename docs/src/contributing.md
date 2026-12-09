# Contributing

Contributions to git-paw are welcome! This guide covers the development workflow.

## Prerequisites

- Rust (stable, per `rust-toolchain.toml`; the MSRV is 1.96, per `rust-version` in `Cargo.toml`)
- tmux
- [just](https://github.com/casey/just) (task runner)

## Getting Started

```bash
git clone https://github.com/bearicorn/git-paw.git
cd git-paw
just check
```

## Development Commands

git-paw uses `just` as a task runner. Key recipes:

| Command | Description |
|---------|-------------|
| `just check` | Run fmt + clippy + tests |
| `just test` | Run all tests (tmux tests included — tmux is a hard dependency) |
| `just verify` | Lint + `cargo deny` + the full suite with `--no-fail-fast` + `cargo audit` |
| `just lint` | Run `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` |
| `just deny` | Run `cargo deny check` |
| `just audit` | Run `cargo audit` |
| `just smoke-all` | Cold-start integration tests (host, plus a container on macOS) |
| `just coverage` | Generate HTML coverage report |
| `just docs` | Build and open mdBook documentation |
| `just api-docs` | Build and open Rustdoc API docs |
| `just build` | Build release binary |
| `just install` | Install from local source |
| `just clean` | Clean build artifacts |

## Building

```bash
# Debug build
cargo build

# Release build
cargo build --release

# Install locally
cargo install --path .

# Run from source without installing
cargo run -- start
```

## Testing

```bash
# All tests, test files side by side (needs cargo-nextest and tmux), then the
# doctests, which nextest skips. `just test` runs both.
cargo nextest run --workspace --all-targets
cargo test --workspace --doc

# Coverage report
cargo llvm-cov --html
# Open: target/llvm-cov/html/index.html
```

Tests are organized as:
- **Unit tests** — `#[cfg(test)]` modules within each source file
- **Integration tests** — `tests/` directory (CLI binary tests, worktree lifecycle, session round-trips)
- **Tmux-dependent tests** — run normally (tmux is a hard dependency)

`cargo test` runs every test binary through `scripts/test-runner.sh` (set in
`.cargo/config.toml`). The runner removes `TMUX`, `TMUX_PANE` and
`GIT_PAW_BROKER_URL`, gives the binary a private tmux server under `/tmp`, and
removes that server when the binary exits. So `cargo test --no-fail-fast` is
safe inside a live git-paw session and in a worker pane, with no variable to
set. cargo nextest uses the same runner, once per test.

nextest runs many tests at once, each in its own process, so `#[serial]` has
no effect under it. A new test must not share a tmux server, broker port, home
folder or repository with another test; the helpers in `tests/helpers` give
each test its own. The runner also sets `SHELL=/bin/sh` and a short boot-prompt pause, so a
test session does not wait on your own shell's start-up.

A test binary run by hand, outside `cargo test`, refuses to start tmux; run it
as:

```bash
env -u TMUX -u TMUX_PANE TMUX_TMPDIR="$(mktemp -d /tmp/git-paw-tmux-XXXXXX)" <binary>
```

Integration tests still apply `helpers::tmux_test_env()` to every command that
starts tmux, so each test gets its own server.

A fixture that starts a stand-in process in a pane (such as `sleep 3600`) calls
`helpers::wait_for_pane_command` before the first liveness read. Long-lived
`git-paw` children a test spawns directly go through `helpers::spawn_paw_child`,
so a run killed before `Drop` has its processes reaped by the next run.

### Known flaky tests

`tests/known_flakes.toml` lists tests known to fail intermittently under load,
each with the observed `symptom` and the date it was `first_seen`.
`tests/flake_register.rs` fails when an entry names a test that no longer exists.

When a registered test fails, check the failure against its `symptom`. If it
matches, re-run it alone to confirm. If it fails some other way, treat it as a
real failure. Automatic retries are not used: they hide the flake the register
keeps visible.

A test leaves the register only when every wait in it polls the condition it
asserts, with no fixed sleep standing in for that condition, and it has passed
ten consecutive runs of its test binary while the rest of the suite runs in
parallel. The commit that removes the entry records those ten runs.

### MSRV

The `msrv` CI job runs `cargo +1.96 check --all-targets --locked` on the
toolchain named by `rust-version` in `Cargo.toml`. Raise the two together:
`tests/ci_workflow_conventions.rs` fails when they differ.

## Code Style

- **Formatting:** `cargo fmt` (config in `rustfmt.toml`)
- **Linting:** `cargo clippy --all-targets -- -D warnings` with pedantic lints enabled
- **No panics:** No `unwrap()` or `expect()` in non-test `src/` code
- **Documentation:** `//!` module-level doc comments, `///` on all public items

The no-panics rule is enforced by the lint gate. `src/lib.rs` and `src/main.rs` carry
`#![warn(clippy::unwrap_used, clippy::expect_used)]`, so `cargo clippy --all-targets -- -D warnings`
fails on a new `unwrap()` or `expect()` anywhere in library or binary code. The repo-root
`clippy.toml` sets `allow-unwrap-in-tests = true` and `allow-expect-in-tests = true`, keeping
`#[test]` functions and `#[cfg(test)]` modules exempt; integration-test crates under `tests/` are
outside the rule.

The gate has two limits. Platform-gated code is linted only on a host where that `cfg` is active,
and CI lints on Linux, so a violation inside a macOS-only block will not be caught there. And an
`#[allow(clippy::expect_used)]` silences the lint by construction, so the suppression set is pinned
by a test (`static_regex_helper_is_the_only_panic_lint_suppression`) rather than by the gate.

Regex patterns fixed at build time are compiled through `static_regex` in `src/static_regex.rs`,
the single audited helper that holds the only `#[allow(clippy::expect_used)]` in non-test code.
Every pattern passed to it is compiled by a unit test, so an invalid static pattern fails
`cargo test` rather than panicking at run time. Patterns that arrive at run time (configuration or
other input) are compiled directly, with the error propagated.

## The library boundary

Command bodies live in the library, in `git_paw::commands`, so the CLI, the MCP server and the
tests drive the same use cases. A command takes a `CommandContext` (repository root and config), an
options struct and an injected `Output` sink, and returns a typed outcome. It never reads the
current directory or stdin, prompts, prints — no `print!`-family macro and no
`std::io::stdout()` / `std::io::stderr()` handle, not even one passed to a helper — attaches a
terminal client, or runs the unattended drive loop. It writes through `Output` and returns; `main.rs`
does the rest. A source audit (`tests/command_library_audit.rs`) enforces this over
`src/commands/`, exempting only `completions.rs` and `broker_host.rs` by name, and a `main.rs`
guard keeps command bodies from creeping back into the entry layer.

## Where agent-facing text lives

Instructions, rules, directives, framing text and task-prompt scaffolding that an agent reads —
in its boot prompt, sidecar, or skill content — belong in a bundled asset under `assets/`
(embedded at compile time via `include_str!`), never assembled from a Rust `push_str!`/`format!`
call. Compiled code keeps the *assembly*: placeholder substitution, conditional inclusion,
per-backend selection, dedupe, and region gating. Assets are what the no-language-leak audit
(`tests/lang_agnostic_skill_audit.rs`) can see; prose compiled into a `&str` literal is invisible
to it, which is exactly how a git-paw-specific assumption once leaked into every consumer's
session. See the `export-agnosticism` dev skill (`.agents/skills/export-agnosticism/`) for the
full export-surface inventory.

## Adding a spec format

Every per-format decision sits behind the `SpecBackend` trait in `src/specs/`, reached through
`SpecBackendKind::backend()`. To add a format:

1. Add the variant to `SpecBackendKind` in `src/specs/mod.rs`, append it to `ALL`, give it a wire
   name in `as_str` (parsing and every list of valid names derive from `ALL`), and add its arm in
   `backend()`.
2. Add a `SpecBackend` impl in a new `src/specs/<format>.rs`. Every per-format method is
   required — the compiler makes the format decide its directory, scanning, doctrine, task
   prompt, spec location (directory or file, tasks file, title file), artifacts, task parsing, opsx gating, governance discovery and
   spec-authoring support. Reuse `parse_checkbox_tasks` and `single_file_artifacts` where they
   fit. Put its path doctrine and task-prompt prose in bundled assets under
   `assets/spec-path-doctrine/` and `assets/boot-task-prompts/`.
3. Add the `SpecsFormat` variant and its `From<SpecsFormat> for SpecBackendKind` arm in
   `src/cli.rs`.
4. Add a fixture and expected row for the format to `src/specs/backend_pin_tests.rs`.

Nothing else should change: code outside `src/specs/` never compares a spec-type string or
matches on `SpecBackendKind`, and `tests/source_audit.rs` fails the build if it does.

## Adding or re-verifying a CLI

Every roster CLI has a row in the [support matrix](supported-clis.md#lifecycle-steps):
one status per lifecycle step, the CLI version it was verified against, and
the date. A step is `verified` only with evidence, and the tier is derived
from the steps. To audit a CLI, or re-verify it after a release:

1. **Install it and run the live smoke.** `git paw doctor --live --cli <name>`
   launches it at `manual` with no prompt in a throwaway repository on a
   private tmux server, and reports detection, launch, readiness, liveness and
   exit. A ⚠ on readiness means its idle screen no longer matches its profile.
2. **Capture each shape the step needs.** With a session running the CLI,
   `git paw __capture-fixture --agent <branch> --case <name> --step <step>`
   writes the pane's screen to `tests/fixtures/clis/<binary>/<version>/` and
   appends an unreviewed case to `manifest.toml` with git-paw's current reading
   as its `expect`. Text evidence (a `--version` banner, `--help`) goes in
   through `--stdin`. Capture the idle screen, the input box before and after
   submit, a working screen, each permission prompt, and every start-up
   dialog or notice.
3. **Review every case.** Check that `expect` is what the screen really
   means, not just what git-paw read, and scrub secrets, account names and
   paths the placeholders (`{{WORKTREE_ROOT}}`, `{{HOME}}`) did not catch.
   Then set `reviewed = true`. An unreviewed case fails the suite.
4. **Attest what only a live run shows.** Add an `[[attestation]]` (step,
   outcome, note, date) for each step that needs one: the boot block acted on,
   readiness, one per approval level for `native-modes`, resume, headless and
   exit.
5. **Record the row.** Set the CLI's `SupportRow` in `src/agent_cli/`:
   version, date and each step's status. A step that does not work is a `gap`
   with a one-line note.
6. **Record findings, do not fix them here.** A shape git-paw misreads is a
   case with `known_gap = "<why>"`, which keeps replaying and passes; file each
   finding as its own change.

`tests/cli_conformance.rs` replays every committed set offline;
`tests/cli_support_matrix_parity.rs` checks the evidence rules. Older version
directories stay and keep replaying, so a regression for users on an older
release still shows.

### Which step each built-in datum serves

A provider ships a datum only when the step it serves is not `unverified`:

| Built-in datum | Step |
|----------------|------|
| Approval flags, operator isolation | `launch` |
| Prompt profile | `prompt-shapes` |
| Start-up dialogs, notices, blocking dialogs, `setup-cli --trust` | `readiness` |
| Native sandbox arguments, mode markers, `setup-cli --allowlist` and `--hooks` | `native-modes` |
| Session-id and resume arguments, conversation lookup | `resume` |
| Headless arguments | `headless` |
| Usage source | `usage` |

Restrict-only deny lists are exempt: they can only take permission away.
Every marker literal a family ships must also appear in one of its reviewed
screen captures.

### Fixture format

```toml
format = 1                 # the manifest format; unknown keys are rejected
cli = "claude"             # must match the directory
version = "2.1.340"        # must match the directory
captured_on = "2026-12-09"
process_name = "claude"    # optional: the foreground process a live pane shows

[[case]]
name = "idle"              # kebab-case, unique in the set
step = "readiness"         # a lifecycle step id
kind = "screen"            # screen | text | process
file = "idle.txt"          # every file is named by a case; none is orphaned
reviewed = true
expect = { readiness = "ready", live_prompt = "false" }
# known_gap = "why git-paw misreads it"

[[attestation]]
step = "exit"
outcome = "pass"
note = "Ctrl-C then Ctrl-D exits; the pane reads as not alive"
attested_on = "2026-12-09"
```

A `screen` case is read with the same detectors the gate and sweep use
(`read_surface`); a `text` case checks the version banner, that each rendered
flag appears in the help text, or the usage parse; a `process` case checks the
liveness rule. Captures awaiting review may wait under
`tests/fixtures/clis-pending/`, which counts as no evidence.

## Commit Format

This project uses [Conventional Commits](https://www.conventionalcommits.org/):

```
<type>(<scope>): <description>

[optional body]

[optional footer(s)]
```

**Types:** `feat`, `fix`, `docs`, `style`, `refactor`, `test`, `ci`, `chore`, `perf`

**Scopes:** `detect`, `git`, `tmux`, `session`, `config`, `interactive`, `error`, `cli`, `docs`, `ci`, `specs`, `agents`, `logging`, `replay`, `init`, `broker`, `dashboard`, `skills`, `supervisor`, `merge-loop`, `user-guide`, `worktree`, `governance`, `learnings`, `pause`

Compound scopes are written `(scope1,scope2,...)` when one change spans several scopes, e.g. `feat(cli,config): add new flag with config wiring`.

**Examples:**
```
feat(tmux): add mouse mode support
fix(session): handle missing state file gracefully
docs: update installation instructions
test(git): add worktree creation edge cases
```

## Branch Naming

```
feat/<description>     # New features
fix/<description>      # Bug fixes
docs/<description>     # Documentation
test/<description>     # Test additions
ci/<description>       # CI/CD changes
```

## Pull Request Process

1. Fork the repository
2. Create a feature branch from `main`
3. Make your changes
4. Ensure `just check` passes (fmt, clippy, tests)
5. Write or update tests as needed
6. Open a PR against `main`

PRs should:
- Have a clear title and description
- Pass all CI checks
- Include tests for new functionality
- Follow the commit format above

## Architecture

See the [Architecture](architecture.md) chapter for an overview of the module structure and design decisions.

New code follows the [Target Architecture](architecture-direction.md): decisions are pure functions, and tmux, git, the broker and the filesystem are reached only through ports named in git-paw's own terms.
