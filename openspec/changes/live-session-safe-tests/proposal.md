## Why

The v0.21 wave-1 dogfood (2026-11-17, git-paw 0.20.0) showed that running git-paw's own test
suite during a session is unsafe, and that the guard meant to make it safe also stops workers
from testing at all.

- **W1-06 (severe).** Full runs of `GIT_PAW_ALLOW_LIVE_SESSION=1 cargo test --no-fail-fast` ran
  in the root checkout and in worker panes. The user's default tmux server, which held the live
  `paw-git-paw` session, died. Worker panes inherit `TMUX` and `TMUX_PANE`, and tmux uses the
  server named in `TMUX`. Any test that does not isolate itself therefore talks to the live
  server. Several do:
  - the in-crate unit tests that start real tmux sessions (`src/tmux/tests.rs`,
    `src/commands/helpers.rs`), which cannot use `tests/helpers` at all;
  - three integration files that run `git paw start` or `tmux new-session` with no socket
    isolation (`tests/stop_confirmation_test.rs`, `tests/rebase_integration.rs`,
    `tests/default_branch_fallback_integration.rs`);
  - `tests/helpers/pty.rs`, which leaves isolation to each caller.
- **W1-15.** The live-session guard (`guard_against_live_session`) refuses whole suites while a
  `paw-*` session is live, unless `GIT_PAW_ALLOW_LIVE_SESSION=1` is set. Workers in Claude auto
  mode are blocked from setting that variable, so they could not run their own test gate.
- **W1-09.** A worker that set a worktree-local `TMUX_TMPDIR` (for example
  `<worktree>/.git-paw/tmp/...`) made tmux socket paths of 123 to 134 bytes. That is over the
  104-byte `sun_path` limit on macOS, and 12 to 19 tmux tests failed with "File name too long".

The workaround that worked was:
`env -u TMUX -u TMUX_PANE TMUX_TMPDIR=$(mktemp -d /tmp/pt.XXXXXX) GIT_PAW_ALLOW_LIVE_SESSION=1 cargo test`.
This change makes that the default for every test process, so a plain `cargo test` is safe.

## What Changes

- **A Cargo test runner isolates every test process.** `.cargo/config.toml` sets a runner for
  Unix targets, `scripts/test-runner.sh`. For a test or bench harness binary, it:
  - removes `TMUX`, `TMUX_PANE` and `GIT_PAW_BROKER_URL`;
  - sets `TMUX_TMPDIR` to a new private directory under a short base (`/tmp`);
  - runs the binary, passes its exit status through, then kills the tmux server in that
    directory and removes the directory, also on Ctrl-C.

  This covers the in-crate unit tests and every integration test binary without a change to
  any of them, including the more than 100 files that never include `tests/helpers`. Binaries started by `cargo run` are passed through untouched.
- **Short socket paths.** Every test socket directory, from the runner or from
  `TmuxTestEnv`, is created under the same short base, not under `$TMPDIR`. A path that would
  still exceed the platform limit fails before tmux starts, with a message naming the path.
- **A bypass fails loudly.** `setup_test_repo`, `tmux_test_env` and the in-crate real-tmux test
  helpers check that the process was isolated. A test binary run without the runner, with
  `TMUX` set, panics before it spawns tmux and says how to run it.
- **The live-session guard is removed.** With isolation as the floor, no test needs the
  default socket, so `guard_against_live_session` and `GIT_PAW_ALLOW_LIVE_SESSION` go away.
  `just verify` and the docs drop the variable. Setting it does nothing.
- **The remaining raw call sites move onto `tmux_test_env`.** The three unisolated integration
  files and `tests/helpers/pty.rs` callers apply the helper, so the existing per-test rule
  holds again on top of the runner.
- **Docs.** `CONTRIBUTING.md`, `docs/src/contributing.md`, the supervisor user guide and the
  AGENTS.md testing gate say: `cargo test --no-fail-fast` is safe inside a live session and in
  a worker pane, with no variable to set.

## Capabilities

### New Capabilities

<!-- none -->

### Modified Capabilities

- `core-ci-hygiene`:
  - ADDED *Every test process starts isolated from the user's tmux server*;
  - ADDED *Test tmux socket paths fit the platform limit*;
  - ADDED *A test process that was not isolated fails before it spawns tmux*;
  - ADDED *The suite runs inside a live session with no opt-out*;
  - MODIFIED *Tmux-spawning tests SHALL use a dedicated tmux socket* (the runner is the floor;
    the helper strips `GIT_PAW_BROKER_URL`; the default-socket scenario no longer needs the
    opt-out);
  - REMOVED *Tests SHALL refuse to run when a live paw-\* session exists on the user's default
    tmux socket*.
- `supervisor-skill-discipline`: MODIFIED *git-paw provides a trustworthy verification recipe*
  (`just verify` runs the suite with no opt-out variable).

## Impact

- **Build config:** new `.cargo/config.toml` (`[target.'cfg(unix)'] runner`) and
  `scripts/test-runner.sh` (POSIX sh, shellcheck-clean).
- **Tests:**
  - `tests/helpers/mod.rs`: a shared `socket_base()`; `TmuxTestEnv::new` creates under it and
    checks the socket path length; an isolation check in `setup_test_repo` and `tmux_test_env`;
    `guard_against_live_session`, `build_offending_session_message` and their tests removed;
  - `src/test_support.rs` (`#[cfg(test)]`): the same isolation check for in-crate tests, called
    by `src/tmux/tests.rs::create_test_session`, `PausePaneSession::new` and
    `src/commands/helpers.rs`'s dashboard probe;
  - `tests/stop_confirmation_test.rs`, `tests/rebase_integration.rs`,
    `tests/default_branch_fallback_integration.rs`: apply `tmux_test_env`;
  - remove the explicit `GIT_PAW_ALLOW_LIVE_SESSION` in `tests/broker_origin_guard.rs`,
    `tests/command_library.rs`, `tests/orchestrator_launch_in_process.rs`, and the "run with"
    notes in three other files;
  - new `tests/test_isolation_e2e.rs`: drives the runner with an outer test-owned server named
    in `TMUX` and a long `TMUX_TMPDIR`.
- **Recipes and CI:** `justfile` (`verify`, `smoke`), `.github/workflows/ci.yml` (drop the
  `unset GIT_PAW_ALLOW_LIVE_SESSION` line).
- **Docs:** `CONTRIBUTING.md` (Testing Conventions), `docs/src/contributing.md`,
  `docs/src/user-guide/supervisor.md` (the `just verify` paragraph), `AGENTS.md` (testing gate).
  The orchestrator skill's testing-gate prose is stack-agnostic and stays as is.
- **Production code:** none. `git paw selftest` keeps its own isolation.
- **Enum-variant ripple:** none.
- **Security / safety:** the runner only removes variables, sets `TMUX_TMPDIR`, and kills the
  tmux server in the directory it created. It never addresses the default socket.
- **Dependency and landing order:** after `ci-test-hygiene` (wave 1, branch
  `feat/ci-test-hygiene`). That change gives `TmuxTestEnv::new` a `git-paw-tmux-` directory
  prefix, an `owner.pid` marker and a reaper that scans `std::env::temp_dir()`, and adds
  `spawn_paw_child` and `wait_until`. This change does not touch the reaper's selection rules,
  `spawn_paw_child` or the waits. It moves the socket base, so the reaper scans `socket_base()`
  instead of `std::env::temp_dir()`, and the runner's per-run directory uses the same prefix and
  marker so the reaper also covers a killed run. If this change lands first, `ci-test-hygiene`
  rebases onto `socket_base()`.
- **Other v0.21 changes:** every change whose gate says
  `GIT_PAW_ALLOW_LIVE_SESSION=1 cargo test --no-fail-fast` keeps working (the variable is
  ignored). Their gates can say `cargo test --no-fail-fast` once this lands.
