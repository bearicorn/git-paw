# Contributing to git-paw

Thanks for your interest in contributing! This guide will help you get started.

## Prerequisites

- **Rust** (stable; MSRV 1.96, per `rust-version` in `Cargo.toml`) — install via [rustup](https://rustup.rs/)
- **git** 2.38 or newer
- **just** — `cargo install just` ([casey/just](https://github.com/casey/just))
- **cargo-nextest** — `cargo install cargo-nextest --locked`
- Optional: podman or docker, for `just smoke-container` (the Linux code paths on a Mac)

## Getting Started

```bash
git clone https://github.com/bearicorn/git-paw.git
cd git-paw
cargo build
just check          # lint + tests
```

## Development Commands

| Command | Description |
|---------|-------------|
| `just check` | Run lint + tests |
| `just test` | Run all tests (nextest, then doctests) |
| `just verify` | Lint + `cargo deny` + the full suite with `--no-fail-fast` + `cargo audit` |
| `just lint` | Run `cargo fmt --check` + `cargo clippy --all-targets -- -D warnings` |
| `just smoke` | Run the integration tests on this machine |
| `just smoke-container` | Run the integration tests in an Ubuntu 24.04 container |
| `just deny` | Run `cargo deny check` (licenses, advisories, duplicate deps) |
| `just audit` | Run `cargo audit` |
| `just coverage` | Generate HTML coverage report |
| `just build` | Build release binary |
| `just install` | Install from local source |
| `just docs` | Build and open mdBook docs |
| `just api-docs` | Build and open Rustdoc |

## Making Changes

### How the code is laid out

`src/core/` makes every decision and touches nothing outside itself: no processes, files, clock
or environment. `src/app/` runs one use case per command through the ports in `src/ports.rs`, and
`src/adapters/` implements them. `tests/architecture.rs` fails when `core/` reaches outside. The
design, with diagrams, is in [`docs/src/architecture.md`](docs/src/architecture.md).

### Branch Naming

Use prefixes that match the type of change:

- `feat/` — new feature (e.g., `feat/land-queue`)
- `fix/` — bug fix (e.g., `fix/held-ref-cleanup`)
- `refactor/` — code restructuring (e.g., `refactor/plan-order`)
- `test/` — test additions (e.g., `test/host-restack`)
- `docs/` — documentation

### Commit Messages

We use [Conventional Commits](https://www.conventionalcommits.org/):

```
<type>(<scope>): <description>

[optional body]
```

**Types:** `feat`, `fix`, `docs`, `style`, `refactor`, `test`, `ci`, `chore`, `perf`

**Examples:**

```
feat(land): restack children after a squash merge
fix(verify): stop a timed-out check's whole process group
docs(user-guide): add a two-day host-mode example
test(clean): cover a branch with no commits of its own
```

### Code Style

- Run `just lint` before committing
- Clippy is configured with `pedantic` warnings — address them
- No `unwrap()` or `expect()` in non-test code — propagate errors with `?`
- Every public item needs a `///` doc comment
- Every module needs a `//!` module doc comment
- Every command from the config is an argument list; never build a shell string

The no-panic rule is lint-enforced. `src/lib.rs` and `src/main.rs` carry
`#![warn(clippy::unwrap_used, clippy::expect_used)]`, so `just lint` fails on a new `unwrap()` or
`expect()` in library or binary code. The repo-root `clippy.toml` exempts `#[test]` functions and
`#[cfg(test)]` modules; integration tests under `tests/` are outside the rule. Platform-gated code
is linted only where its `cfg` is active, and CI lints on Linux, so check a
`#[cfg(target_os = "macos")]` block on a Mac.

### Where agent-facing text lives

Text an agent reads (the `git paw help agents` page, the `AGENTS.md` line `init` prints, hold
prompts) stays project-agnostic and vendor-neutral: it names no agent CLI and none of git-paw's own
conventions. The page is `src/app/help_agents.md`, compiled in. See the `export-agnosticism` dev
skill.

### Testing Conventions

- Decisions in `src/core/` get unit tests, usually tables, at the bottom of their module.
- Commands in `src/app/` get tests at the bottom of their module (`land` in `src/app/land/tests/`),
  with real git in a temporary repository and `src/testing.rs`'s stand-ins for processes, the clock and
  the terminal.
- What needs a real process (arguments, exit codes, signals, time limits) gets an integration test in
  `tests/` that runs the built binary. `tests/common/` makes the repository and seals `HOME`, `XDG_CONFIG_HOME`,
  `XDG_STATE_HOME` and git's global config per test, so a test never reads or writes your own.
- Host mode is tested against a bare remote and a fake host command that keeps requests in files
  (`tests/land_host.rs`); no test talks to a real host.
- Every OpenSpec scenario maps to at least one test.
- Tests must be behavioural: assert what a person or script sees (exit codes, `--json`, refs,
  files), not private state.

### MSRV

The `msrv` CI job runs `cargo +1.96 check --all-targets --locked` on the toolchain named by
`rust-version` in `Cargo.toml`. Raise the two together.

### CI jobs

| Job | Runner | Runs |
|---|---|---|
| `Coverage (Linux)` | `ubuntu-latest` | The whole suite under `cargo llvm-cov`, headless (`TERM=dumb`), failing below 80% line coverage. It is the only Linux test run. |
| `Test (macos-15)` | `macos-15`, the runner cargo-dist builds the macOS release on | The whole suite with nextest, then the doctests. |
| `Lint`, `MSRV`, `Security Audit` | `ubuntu-latest` | `cargo fmt --check` and clippy; `cargo check` on the MSRV; `cargo audit` and `cargo deny`. |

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
- [ ] Docs updated: `--help`, README, the mdBook pages and the configuration reference
- [ ] Commit messages follow Conventional Commits

## Adding a host preset

A preset is data, not code: add `presets/hosts/<host>.toml` with `request`, `state`, `retarget`
and `login`, register it where `github` and `gitlab` are loaded, document it in
`docs/src/user-guide/host-presets.md`, and test its `state` output against the contract in
`src/core/requests.rs`.

## Questions?

Open an [issue](https://github.com/bearicorn/git-paw/issues) or start a [discussion](https://github.com/bearicorn/git-paw/discussions).
